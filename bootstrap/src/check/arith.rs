//! `arith`, the procedure that decides linear arithmetic over the integers.
//!
//! A fact or a goal is a formula whose atoms say that a sum of variables, each
//! times a whole number, plus a whole number, is at least zero, joined with
//! `and` and `or`. A goal is proven when no values of the variables make the
//! facts true and the goal false, which is decided exactly, by the Omega test.
//! It never looks at the size of a variable's range, so the time it takes
//! depends on the formulas alone.
//!
//! For every fact it decides, `arith` produces a [`Refutation`] in the kernel's
//! steps and has [`crate::kernel::arith::check`] verify it before accepting.
//!
//! When a number grows beyond what 128 bits hold, the goal is not proven.

use std::cell::{Cell, RefCell};
use std::collections::BTreeMap;

use crate::kernel::arith::{self as kernel, End, Refutation, Step};
pub use crate::kernel::arith::{Formula, Lin};

/// A recorded proof: the facts, the goal, and the kernel-checked refutation.
pub type Recorded = (Vec<Formula>, Formula, Refutation);

type Choice<'a> = (usize, &'a [Formula]);
type WayPart<'a> = (Vec<Con>, Vec<Choice<'a>>);

thread_local! {
    static RECORDING: Cell<bool> = const { Cell::new(false) };
    static RECORDED: RefCell<Vec<Recorded>> = const { RefCell::new(Vec::new()) };
}

/// Runs `f` while recording every `(facts, goal, proof)` that `arith` decides.
pub(crate) fn record_proofs<T>(f: impl FnOnce() -> T) -> (T, Vec<Recorded>) {
    struct Guard(bool);
    impl Drop for Guard {
        fn drop(&mut self) {
            RECORDING.set(self.0);
        }
    }
    let prev = RECORDING.replace(true);
    let _guard = Guard(prev);
    let saved = RECORDED.with(|r| std::mem::take(&mut *r.borrow_mut()));
    let out = f();
    let collected = RECORDED.with(|r| std::mem::replace(&mut *r.borrow_mut(), saved));
    (out, collected)
}

/// Whether `record_proofs` is currently active on this thread.
pub(super) fn is_recording_proofs() -> bool {
    RECORDING.get()
}

/// Whether the goal follows from the facts: no values of the variables make
/// every fact true and the goal false, witnessed by a proof the kernel checks.
pub fn proves(facts: &[Formula], goal: &Formula) -> bool {
    crate::work::proof();
    let Some(proof) = prove(facts, goal) else {
        return false;
    };
    if kernel::check(facts, goal, &proof).is_err() {
        return false;
    }
    if RECORDING.get() {
        RECORDED.with(|r| r.borrow_mut().push((facts.to_vec(), goal.clone(), proof)));
    }
    true
}

/// Produces a kernel-checkable refutation of `facts ∧ ¬goal`, or `None` if
/// satisfiable or on `i128` overflow.
pub fn prove(facts: &[Formula], goal: &Formula) -> Option<Refutation> {
    let denied = goal.not()?;
    let mut atoms = Vec::new();
    let mut choices = Vec::new();
    let mut c_len = 0;
    let mut d_len = 0;
    for f in facts {
        assume(f, &mut c_len, &mut atoms, &mut d_len, &mut choices);
    }
    assume(&denied, &mut c_len, &mut atoms, &mut d_len, &mut choices);
    let mut fresh = Fresh::new(facts, goal);
    refute(atoms, &choices, c_len, d_len, &mut fresh).ok()?
}

/// Whether, in each case the facts leave once every `or` among them is
/// decided, one of `ways` follows from that case alone, witnessed by a proof
/// of `facts => Or(ways)` that the kernel checks.
pub fn proves_one_of(facts: &[Formula], ways: &[Formula]) -> bool {
    crate::work::proof();
    let goal = Formula::Or(ways.to_vec());
    let Some(denied) = goal.not() else {
        return false;
    };
    let Formula::And(denied_ways) = &denied else {
        unreachable!("not of Or is And");
    };
    let mut fact_atoms = Vec::new();
    let mut fact_choices = Vec::new();
    let mut c_len = 0;
    let mut d_len = 0;
    for f in facts {
        assume(
            f,
            &mut c_len,
            &mut fact_atoms,
            &mut d_len,
            &mut fact_choices,
        );
    }
    let mut way_parts: Vec<WayPart<'_>> = Vec::with_capacity(denied_ways.len());
    for dw in denied_ways {
        let mut w_atoms = Vec::new();
        let mut w_choices = Vec::new();
        assume(dw, &mut c_len, &mut w_atoms, &mut d_len, &mut w_choices);
        way_parts.push((w_atoms, w_choices));
    }
    let mut fresh = Fresh::new(facts, &goal);
    let Ok(Some(proof)) = refute_one_of(
        fact_atoms,
        &fact_choices,
        c_len,
        d_len,
        &way_parts,
        &mut fresh,
    ) else {
        return false;
    };
    if kernel::check(facts, &goal, &proof).is_err() {
        return false;
    }
    if RECORDING.get() {
        RECORDED.with(|r| r.borrow_mut().push((facts.to_vec(), goal, proof)));
    }
    true
}

/// Lazily computes a fresh variable ID strictly greater than all variables in
/// `facts` and `goal`, only when Pugh's non-unit equation elimination needs one.
struct Fresh<'a> {
    facts: &'a [Formula],
    goal: &'a Formula,
    next: Option<usize>,
}

impl<'a> Fresh<'a> {
    fn new(facts: &'a [Formula], goal: &'a Formula) -> Self {
        Fresh {
            facts,
            goal,
            next: None,
        }
    }

    fn alloc(&mut self) -> usize {
        let next = match self.next {
            Some(n) => n,
            None => {
                let mut max_v: Option<usize> = None;
                for f in self.facts {
                    max_var_formula(f, &mut max_v);
                }
                max_var_formula(self.goal, &mut max_v);
                max_v.map_or(0, |v| v + 1)
            }
        };
        self.next = Some(next + 1);
        next
    }
}

fn max_var_formula(f: &Formula, out: &mut Option<usize>) {
    match f {
        Formula::Ge(l) => {
            if let Some(&v) = l.terms.keys().next_back() {
                *out = Some(out.map_or(v, |cur| cur.max(v)));
            }
        }
        Formula::And(items) | Formula::Or(items) => {
            for item in items {
                max_var_formula(item, out);
            }
        }
    }
}

/// Flattens `f` in the exact same left-to-right order as `kernel::arith::State::assume`.
fn assume<'a>(
    f: &'a Formula,
    c_len: &mut usize,
    atoms: &mut Vec<Con>,
    d_len: &mut usize,
    choices: &mut Vec<(usize, &'a [Formula])>,
) {
    match f {
        Formula::Ge(l) => {
            let id = *c_len;
            *c_len += 1;
            atoms.push(Con {
                co: l.terms.clone(),
                c: l.constant,
                id,
            });
        }
        Formula::And(items) => {
            for item in items {
                assume(item, c_len, atoms, d_len, choices);
            }
        }
        Formula::Or(items) => {
            let idx = *d_len;
            *d_len += 1;
            choices.push((idx, items));
        }
    }
}

/// Refutes `atoms` together with `choices`, returning `Ok(None)` if satisfiable.
fn refute(
    atoms: Vec<Con>,
    choices: &[(usize, &[Formula])],
    c_len: usize,
    d_len: usize,
    fresh: &mut Fresh,
) -> Res<Option<Refutation>> {
    let Some((&(disj_idx, first), rest)) = choices.split_first() else {
        return feasible_prove(atoms, c_len, fresh);
    };
    if let Some(r) = feasible_prove(atoms.clone(), c_len, fresh)? {
        return Ok(Some(r));
    }
    let mut branches = Vec::with_capacity(first.len());
    for side in first {
        let mut b_atoms = atoms.clone();
        let mut b_choices = rest.to_vec();
        let mut b_c_len = c_len;
        let mut b_d_len = d_len;
        assume(
            side,
            &mut b_c_len,
            &mut b_atoms,
            &mut b_d_len,
            &mut b_choices,
        );
        let Some(branch) = refute(b_atoms, &b_choices, b_c_len, b_d_len, fresh)? else {
            return Ok(None);
        };
        branches.push(branch);
    }
    Ok(Some(Refutation {
        steps: Vec::new(),
        end: End::Or {
            index: disj_idx,
            branches,
        },
    }))
}

/// Splits `fact_choices` and at each leaf refutes either `fact_atoms` alone or
/// `fact_atoms` together with one of `way_parts`.
fn refute_one_of(
    fact_atoms: Vec<Con>,
    fact_choices: &[Choice<'_>],
    c_len: usize,
    d_len: usize,
    way_parts: &[WayPart<'_>],
    fresh: &mut Fresh,
) -> Res<Option<Refutation>> {
    if let Some(r) = feasible_prove(fact_atoms.clone(), c_len, fresh)? {
        return Ok(Some(r));
    }
    let Some((&(disj_idx, first), rest)) = fact_choices.split_first() else {
        for (w_atoms, w_choices) in way_parts {
            let mut combined = fact_atoms.clone();
            combined.extend(w_atoms.iter().cloned());
            if let Some(r) = refute(combined, w_choices, c_len, d_len, fresh)? {
                return Ok(Some(r));
            }
        }
        return Ok(None);
    };
    let mut branches = Vec::with_capacity(first.len());
    for side in first {
        let mut b_atoms = fact_atoms.clone();
        let mut b_choices = rest.to_vec();
        let mut b_c_len = c_len;
        let mut b_d_len = d_len;
        assume(
            side,
            &mut b_c_len,
            &mut b_atoms,
            &mut b_d_len,
            &mut b_choices,
        );
        let Some(branch) = refute_one_of(b_atoms, &b_choices, b_c_len, b_d_len, way_parts, fresh)?
        else {
            return Ok(None);
        };
        branches.push(branch);
    }
    Ok(Some(Refutation {
        steps: Vec::new(),
        end: End::Or {
            index: disj_idx,
            branches,
        },
    }))
}

/// A number grew past 128 bits.
struct Overflow;

type Res<T> = Result<T, Overflow>;

fn add(a: i128, b: i128) -> Res<i128> {
    a.checked_add(b).ok_or(Overflow)
}

fn sub(a: i128, b: i128) -> Res<i128> {
    a.checked_sub(b).ok_or(Overflow)
}

fn mul(a: i128, b: i128) -> Res<i128> {
    a.checked_mul(b).ok_or(Overflow)
}

fn neg(a: i128) -> Res<i128> {
    a.checked_neg().ok_or(Overflow)
}

fn gcd(a: i128, b: i128) -> i128 {
    let (mut a, mut b) = (a.unsigned_abs(), b.unsigned_abs());
    while b != 0 {
        (a, b) = (b, a % b);
    }
    a as i128
}

/// A constraint: the sum of each variable times its number, plus `c`, is at
/// least zero, together with its derivation ID.
#[derive(Clone, Debug)]
struct Con {
    co: BTreeMap<usize, i128>,
    c: i128,
    id: usize,
}

/// A derivation node in the arena during a `feasible_prove` call.
#[derive(Clone, Debug)]
enum Node {
    Combine {
        a: usize,
        wa: i128,
        b: usize,
        wb: i128,
    },
    Divide {
        from: usize,
        by: i128,
    },
    DefinePos {
        var: usize,
        expr: Lin,
    },
    DefineNeg {
        def_pos: usize,
    },
}

fn push_node(nodes: &mut Vec<Node>, base_len: usize, node: Node) -> usize {
    let id = base_len + nodes.len();
    nodes.push(node);
    id
}

/// Traces backwards from `targets` through `nodes` (which start at `base_len`)
/// and emits only the needed steps in topological order, returning the steps,
/// the remapped target IDs, and the new kernel constraint count.
fn emit_needed(
    base_len: usize,
    nodes: &[Node],
    targets: &[usize],
) -> (Vec<Step>, Vec<usize>, usize) {
    if targets.iter().all(|&t| t < base_len) {
        return (Vec::new(), targets.to_vec(), base_len);
    }
    let mut visited = vec![false; nodes.len()];
    let mut stack: Vec<usize> = targets.to_vec();
    while let Some(id) = stack.pop() {
        if id < base_len {
            continue;
        }
        let idx = id - base_len;
        if visited[idx] {
            continue;
        }
        visited[idx] = true;
        match &nodes[idx] {
            Node::Combine { a, b, .. } => {
                stack.push(*a);
                stack.push(*b);
            }
            Node::Divide { from, .. } => {
                stack.push(*from);
            }
            Node::DefinePos { .. } => {}
            Node::DefineNeg { def_pos } => {
                stack.push(*def_pos);
            }
        }
    }
    let mut remap = vec![0usize; nodes.len()];
    let mut steps = Vec::new();
    let mut out_id = base_len;
    let map = |id: usize, remap: &[usize]| -> usize {
        if id < base_len {
            id
        } else {
            remap[id - base_len]
        }
    };
    for (idx, node) in nodes.iter().enumerate() {
        if !visited[idx] {
            continue;
        }
        match node {
            Node::Combine { a, wa, b, wb } => {
                steps.push(Step::Combine {
                    a: map(*a, &remap),
                    wa: *wa,
                    b: map(*b, &remap),
                    wb: *wb,
                });
                remap[idx] = out_id;
                out_id += 1;
            }
            Node::Divide { from, by } => {
                steps.push(Step::Divide {
                    from: map(*from, &remap),
                    by: *by,
                });
                remap[idx] = out_id;
                out_id += 1;
            }
            Node::DefinePos { var, expr } => {
                steps.push(Step::Define {
                    var: *var,
                    expr: expr.clone(),
                });
                remap[idx] = out_id;
                if idx + 1 < nodes.len() {
                    remap[idx + 1] = out_id + 1;
                }
                out_id += 2;
            }
            Node::DefineNeg { .. } => {
                // Emitted and remapped by the immediately preceding `DefinePos`.
            }
        }
    }
    let mapped_targets = targets.iter().map(|&t| map(t, &remap)).collect();
    (steps, mapped_targets, out_id)
}

/// Emits a `Refutation` ending in `End::False(contra_id)` with only the live
/// steps contributing to `contra_id`.
fn finish_false(base_len: usize, nodes: &[Node], contra_id: usize) -> Refutation {
    let (steps, mapped, _) = emit_needed(base_len, nodes, &[contra_id]);
    Refutation {
        steps,
        end: End::False(mapped[0]),
    }
}

/// What normalizing a constraint finds.
enum Norm {
    /// It holds whatever the values are.
    Always,
    /// It holds for no values, with the ID of the contradicting constraint.
    Never(usize),
    Keep(Con),
}

/// Divides a constraint by what its numbers have in common, which for
/// whole numbers rounds the constant down, so that `2x + 1 >= 0` is
/// `x >= 0`.
fn normalize(mut con: Con, base_len: usize, nodes: &mut Vec<Node>) -> Norm {
    con.co.retain(|_, k| *k != 0);
    let mut g = 0i128;
    for &k in con.co.values() {
        if k == 1 || k == -1 {
            g = 1;
            break;
        }
        g = gcd(g, k);
        if g == 1 {
            break;
        }
    }
    if g == 0 {
        return if con.c >= 0 {
            Norm::Always
        } else {
            Norm::Never(con.id)
        };
    }
    if g > 1 {
        for k in con.co.values_mut() {
            *k /= g;
        }
        con.c = con.c.div_euclid(g);
        con.id = push_node(
            nodes,
            base_len,
            Node::Divide {
                from: con.id,
                by: g,
            },
        );
    }
    Norm::Keep(con)
}

/// Decides whether `cs` is infeasible over the integers by the Omega test,
/// returning `Ok(Some(refutation))` when UNSAT and `Ok(None)` when SAT.
///
/// Variable-disjoint components are solved independently (checking the
/// component containing the last constraint, i.e. the negated goal, first)
/// so unrelated background constraints cannot trigger cross-component work.
fn feasible_prove(cs: Vec<Con>, base_len: usize, fresh: &mut Fresh) -> Res<Option<Refutation>> {
    if cs.len() <= 2 {
        let mut nodes = Vec::new();
        return feasible_with_arena(cs, base_len, &mut nodes, fresh);
    }
    let last_orig = cs.len() - 1;
    let mut active: Vec<(usize, Con)> = Vec::with_capacity(cs.len());
    for (orig_idx, con) in cs.into_iter().enumerate() {
        if con.co.values().all(|&k| k == 0) {
            if con.c < 0 {
                return Ok(Some(finish_false(base_len, &[], con.id)));
            }
            continue;
        }
        active.push((orig_idx, con));
    }
    if active.is_empty() {
        return Ok(None);
    }
    let n = active.len();
    let mut parent: Vec<usize> = (0..n).collect();
    fn find(parent: &mut [usize], mut x: usize) -> usize {
        while parent[x] != x {
            parent[x] = parent[parent[x]];
            x = parent[x];
        }
        x
    }
    let mut var_owner: crate::hash::Map<usize, usize> = crate::hash::Map::default();
    for (i, (_, con)) in active.iter().enumerate() {
        for (&v, &k) in &con.co {
            if k == 0 {
                continue;
            }
            if let Some(&j) = var_owner.get(&v) {
                let ri = find(&mut parent, i);
                let rj = find(&mut parent, j);
                if ri != rj {
                    parent[ri.max(rj)] = ri.min(rj);
                }
            } else {
                var_owner.insert(v, i);
            }
        }
    }
    let mut goal_root: Option<usize> = None;
    let mut comp_idx: crate::hash::Map<usize, usize> = crate::hash::Map::default();
    let mut comps: Vec<(usize, Vec<Con>)> = Vec::new();
    for (i, (orig_idx, con)) in active.into_iter().enumerate() {
        let r = find(&mut parent, i);
        if orig_idx == last_orig {
            goal_root = Some(r);
        }
        if let Some(&ci) = comp_idx.get(&r) {
            comps[ci].1.push(con);
        } else {
            let ci = comps.len();
            comp_idx.insert(r, ci);
            comps.push((r, vec![con]));
        }
    }
    if comps.len() == 1 {
        let mut nodes = Vec::new();
        return feasible_with_arena(comps.pop().unwrap().1, base_len, &mut nodes, fresh);
    }
    // Check the component containing the negated goal first, then smallest
    // components first for fast early UNSAT detection.
    comps.sort_by_key(|(r, c)| (Some(*r) != goal_root, c.len(), *r));
    for (_, comp) in comps {
        let mut nodes = Vec::new();
        if let Some(r) = feasible_with_arena(comp, base_len, &mut nodes, fresh)? {
            return Ok(Some(r));
        }
    }
    Ok(None)
}

fn feasible_with_arena(
    mut cs: Vec<Con>,
    base_len: usize,
    nodes: &mut Vec<Node>,
    fresh: &mut Fresh,
) -> Res<Option<Refutation>> {
    let mut key_buf: Vec<(usize, i128)> = Vec::new();
    let mut opp_buf: Vec<(usize, i128)> = Vec::new();
    loop {
        let mut kept_map: crate::hash::Map<Vec<(usize, i128)>, usize> = crate::hash::Map::default();
        let mut kept_list: Vec<Con> = Vec::with_capacity(cs.len());
        for con in cs {
            match normalize(con, base_len, nodes) {
                Norm::Never(id) => return Ok(Some(finish_false(base_len, nodes, id))),
                Norm::Always => {}
                Norm::Keep(con) => {
                    key_buf.clear();
                    key_buf.extend(con.co.iter().map(|(&v, &k)| (v, k)));
                    if let Some(&idx) = kept_map.get(&key_buf) {
                        if con.c < kept_list[idx].c {
                            kept_list[idx] = con;
                        }
                    } else {
                        let idx = kept_list.len();
                        kept_list.push(con);
                        kept_map.insert(key_buf.clone(), idx);
                    }
                }
            }
        }
        // Two constraints that bound a sum from both sides at once are an
        // equation, which is solved for a variable.
        let mut equation: Option<(usize, usize)> = None;
        let mut equation_min: Option<i128> = None;
        for (idx, con) in kept_list.iter().enumerate() {
            opp_buf.clear();
            opp_buf.extend(con.co.iter().map(|(&v, &k)| (v, -k)));
            if let Some(&other_idx) = kept_map.get(&opp_buf) {
                if other_idx < idx {
                    continue;
                }
                let other = &kept_list[other_idx];
                match add(con.c, other.c)? {
                    s if s < 0 => {
                        let contra = push_node(
                            nodes,
                            base_len,
                            Node::Combine {
                                a: con.id,
                                wa: 1,
                                b: other.id,
                                wb: 1,
                            },
                        );
                        return Ok(Some(finish_false(base_len, nodes, contra)));
                    }
                    0 => {
                        // The equation whose smallest number is the smallest
                        // is solved first, so that one with a number 1 is.
                        let smallest = con.co.values().map(|k| k.abs()).min();
                        if equation_min.is_none() || smallest < equation_min {
                            equation_min = smallest;
                            equation = Some((idx, other_idx));
                        }
                    }
                    _ => {}
                }
            }
        }
        cs = kept_list;
        if let Some((i_pos, i_neg)) = equation {
            let eq_pos = cs[i_pos].clone();
            let eq_neg = cs[i_neg].clone();
            cs = solve_equation(cs, &eq_pos, &eq_neg, base_len, nodes, fresh)?;
            continue;
        }
        let mut vars: Vec<usize> = cs.iter().flat_map(|c| c.co.keys().copied()).collect();
        vars.sort_unstable();
        vars.dedup();
        if vars.is_empty() {
            return Ok(None);
        }
        // A variable with bounds on one side only can always be satisfied,
        // so what mentions it is left out.
        let one_sided = vars.iter().copied().find(|v| {
            let (mut below, mut above) = (false, false);
            for con in &cs {
                match con.co.get(v) {
                    Some(k) if *k > 0 => below = true,
                    Some(_) => above = true,
                    None => {}
                }
            }
            !(below && above)
        });
        if let Some(v) = one_sided {
            cs.retain(|c| !c.co.contains_key(&v));
            continue;
        }
        // The variable whose elimination is exact, or else the one with the
        // fewest pairs of bounds.
        let mut best: Option<(bool, usize, usize)> = None;
        for v in &vars {
            let (mut lowers, mut uppers) = (0usize, 0usize);
            let (mut lower_unit, mut upper_unit) = (true, true);
            for con in &cs {
                match con.co.get(v) {
                    Some(k) if *k > 0 => {
                        lowers += 1;
                        lower_unit &= *k == 1;
                    }
                    Some(k) => {
                        uppers += 1;
                        upper_unit &= *k == -1;
                    }
                    None => {}
                }
            }
            let candidate = (!(lower_unit || upper_unit), lowers * uppers, *v);
            if best.is_none_or(|b| candidate < b) {
                best = Some(candidate);
            }
        }
        let (inexact, _, v) = best.expect("a variable");
        let (lowers, uppers, others) = split(&cs, v);
        let mark = nodes.len();
        let real = pairs(&lowers, &uppers, v, base_len, nodes)?;
        if !inexact {
            cs = [others, real].concat();
            continue;
        }
        if let Some(r) =
            feasible_with_arena([others.clone(), real].concat(), base_len, nodes, fresh)?
        {
            return Ok(Some(r));
        }
        // Real shadow was SAT; discard nodes added only for the real-shadow attempt.
        nodes.truncate(mark);

        // Quick satisfiability check on the dark shadow: if dark shadow is SAT,
        // the system is SAT and no proof is needed.
        let dark_plain = dark_pairs_plain(&lowers, &uppers, v)?;
        if feasible_bool([others.clone(), dark_plain].concat())? {
            return Ok(None);
        }

        // Dark shadow is UNSAT. Emit the pre-split steps for `others`, `lowers`,
        // and `uppers`, then build the integer case-split proof over gray-shadow
        // splinters and the dark shadow.
        let mut roots: Vec<usize> = Vec::with_capacity(others.len() + lowers.len() + uppers.len());
        roots.extend(others.iter().map(|c| c.id));
        roots.extend(lowers.iter().map(|c| c.id));
        roots.extend(uppers.iter().map(|c| c.id));
        let (pre_steps, mapped, next_base) = emit_needed(base_len, nodes, &roots);
        let mut cursor = 0;
        let mut m_others = others;
        for c in &mut m_others {
            c.id = mapped[cursor];
            cursor += 1;
        }
        let mut m_lowers = lowers;
        for c in &mut m_lowers {
            c.id = mapped[cursor];
            cursor += 1;
        }
        let mut m_uppers = uppers;
        for c in &mut m_uppers {
            c.id = mapped[cursor];
            cursor += 1;
        }
        let m_all: Vec<Con> = m_others
            .iter()
            .chain(&m_lowers)
            .chain(&m_uppers)
            .cloned()
            .collect();
        let widest = m_uppers.iter().map(|u| -u.co[&v]).max().expect("an upper");
        let Some(split_ref) = refute_dark_and_splinters(
            &m_all,
            &m_others,
            &m_lowers,
            &m_uppers,
            v,
            widest,
            0,
            Vec::new(),
            next_base,
            fresh,
        )?
        else {
            return Ok(None);
        };
        let mut out = if pre_steps.is_empty() {
            split_ref
        } else {
            let mut steps = pre_steps;
            steps.extend(split_ref.steps);
            Refutation {
                steps,
                end: split_ref.end,
            }
        };
        if !out.steps.is_empty() {
            out = prune_pre_steps(out, base_len);
        }
        return Ok(Some(out));
    }
}

/// Builds the nested `Split` proof for inexact elimination:
/// for each lower bound `L` with coefficient `a >= 2`, splits on `L >= most + 1`
/// vs `L <= most`:
/// - under `L <= most`, splits into exact splinters `L = 0, 1, ..., most`;
/// - under `L >= most + 1` for all such lowers, combines `b * (L - (most + 1)) + a * U`
///   (which is at least as strong as the dark shadow) and refutes `[others, dark]`.
#[allow(clippy::too_many_arguments)]
fn refute_dark_and_splinters(
    all_cs: &[Con],
    others: &[Con],
    lowers: &[Con],
    uppers: &[Con],
    v: usize,
    widest: i128,
    idx: usize,
    mut boosted: Vec<(usize, Con)>,
    base_len: usize,
    fresh: &mut Fresh,
) -> Res<Option<Refutation>> {
    if idx == lowers.len() {
        // Every lower with `a >= 2` now has a boosted constraint `L - (most + 1) >= 0`.
        // Combine each (lower, upper) pair to obtain constraints <= dark shadow.
        let mut nodes = Vec::new();
        let mut dark_cs = others.to_vec();
        for (l_idx, lower) in lowers.iter().enumerate() {
            let a = lower.co[&v];
            let src = boosted
                .iter()
                .find(|(i, _)| *i == l_idx)
                .map_or(lower, |(_, b)| b);
            for upper in uppers {
                let b = -upper.co[&v];
                let use_lower = if a >= 2 && b >= 2 { src } else { lower };
                let mut con = Con {
                    co: BTreeMap::new(),
                    c: add(mul(b, use_lower.c)?, mul(a, upper.c)?)?,
                    id: push_node(
                        &mut nodes,
                        base_len,
                        Node::Combine {
                            a: use_lower.id,
                            wa: b,
                            b: upper.id,
                            wb: a,
                        },
                    ),
                };
                for (w, k) in &use_lower.co {
                    if *w != v {
                        let entry = con.co.entry(*w).or_insert(0);
                        *entry = add(*entry, mul(b, *k)?)?;
                    }
                }
                for (w, k) in &upper.co {
                    if *w != v {
                        let entry = con.co.entry(*w).or_insert(0);
                        *entry = add(*entry, mul(a, *k)?)?;
                    }
                }
                dark_cs.push(con);
            }
        }
        return feasible_with_arena(dark_cs, base_len, &mut nodes, fresh);
    }

    let lower = &lowers[idx];
    let a = lower.co[&v];
    if a < 2 {
        return refute_dark_and_splinters(
            all_cs,
            others,
            lowers,
            uppers,
            v,
            widest,
            idx + 1,
            boosted,
            base_len,
            fresh,
        );
    }
    let most = sub(sub(mul(a, widest)?, a)?, widest)? / widest;
    let split_lin = Lin {
        terms: lower.co.clone(),
        constant: sub(lower.c, add(most, 1)?)?,
    };

    // Pos branch: `L - (most + 1) >= 0` at index `base_len`.
    let pos_con = Con {
        co: split_lin.terms.clone(),
        c: split_lin.constant,
        id: base_len,
    };
    boosted.push((idx, pos_con));
    let Some(pos_ref) = refute_dark_and_splinters(
        all_cs,
        others,
        lowers,
        uppers,
        v,
        widest,
        idx + 1,
        boosted,
        base_len + 1,
        fresh,
    )?
    else {
        return Ok(None);
    };
    let pos_ref = match elide_unused_split(pos_ref, base_len) {
        Ok(elided) => return Ok(Some(elided)),
        Err(r) => r,
    };

    // Neg branch: `-(L - (most + 1)) - 1 >= 0`, i.e., `-L + most >= 0` (`L <= most`).
    let neg_id = base_len;
    let Some(neg_ref) = refute_splinters(
        all_cs,
        lower,
        lower.id,
        neg_id,
        0,
        most,
        base_len + 1,
        fresh,
    )?
    else {
        return Ok(None);
    };
    let neg_ref = match elide_unused_split(neg_ref, base_len) {
        Ok(elided) => return Ok(Some(elided)),
        Err(r) => r,
    };

    Ok(Some(Refutation {
        steps: Vec::new(),
        end: End::Split {
            lin: split_lin,
            pos: Box::new(pos_ref),
            neg: Box::new(neg_ref),
        },
    }))
}

/// If `r` never references constraint `pushed_id`, shifts all constraint IDs
/// above `pushed_id` down by 1 and returns `Ok(r)` so the enclosing `Split`
/// can be elided.
fn elide_unused_split(mut r: Refutation, pushed_id: usize) -> Result<Refutation, Refutation> {
    let mut used = [false];
    mark_refutation_refs(&r, pushed_id, pushed_id + 1, &mut used);
    if !used[0] {
        remap_refutation(&mut r, pushed_id, pushed_id + 1, &[0], 1);
        Ok(r)
    } else {
        Err(r)
    }
}

/// Splits `i <= L <= most` into exact splinters `L = i, i + 1, ..., most`.
#[allow(clippy::too_many_arguments)]
fn refute_splinters(
    all_cs: &[Con],
    lower: &Con,
    ge_id: usize,
    le_id: usize,
    i: i128,
    most: i128,
    base_len: usize,
    fresh: &mut Fresh,
) -> Res<Option<Refutation>> {
    if i == most {
        let up = Con {
            co: lower.co.clone(),
            c: sub(lower.c, i)?,
            id: ge_id,
        };
        let mut down = Con {
            co: BTreeMap::new(),
            c: neg(up.c)?,
            id: le_id,
        };
        for (w, k) in &up.co {
            down.co.insert(*w, neg(*k)?);
        }
        let mut cs = all_cs.to_vec();
        cs.push(up);
        cs.push(down);
        return feasible_prove(cs, base_len, fresh);
    }
    // Split on `L - (i + 1) >= 0` vs `-L + i >= 0`.
    let split_lin = Lin {
        terms: lower.co.clone(),
        constant: sub(lower.c, add(i, 1)?)?,
    };
    // Neg branch: `-L + i >= 0` at `base_len`, paired with `ge_id` (`L - i >= 0`).
    let up = Con {
        co: lower.co.clone(),
        c: sub(lower.c, i)?,
        id: ge_id,
    };
    let mut down = Con {
        co: BTreeMap::new(),
        c: neg(up.c)?,
        id: base_len,
    };
    for (w, k) in &up.co {
        down.co.insert(*w, neg(*k)?);
    }
    let mut cs = all_cs.to_vec();
    cs.push(up);
    cs.push(down);
    let Some(neg_ref) = feasible_prove(cs, base_len + 1, fresh)? else {
        return Ok(None);
    };
    let neg_ref = match elide_unused_split(neg_ref, base_len) {
        Ok(elided) => return Ok(Some(elided)),
        Err(r) => r,
    };
    // Pos branch: `L - (i + 1) >= 0` at `base_len`.
    let Some(pos_ref) = refute_splinters(
        all_cs,
        lower,
        base_len,
        le_id,
        add(i, 1)?,
        most,
        base_len + 1,
        fresh,
    )?
    else {
        return Ok(None);
    };
    let pos_ref = match elide_unused_split(pos_ref, base_len) {
        Ok(elided) => return Ok(Some(elided)),
        Err(r) => r,
    };
    Ok(Some(Refutation {
        steps: Vec::new(),
        end: End::Split {
            lin: split_lin,
            pos: Box::new(pos_ref),
            neg: Box::new(neg_ref),
        },
    }))
}

/// Drops any step in `r.steps` whose derived constraint(s) are never referenced
/// anywhere in `r.steps` or `r.end`, renumbering all constraint indices >= `base_len`.
fn prune_pre_steps(r: Refutation, base_len: usize) -> Refutation {
    if r.steps.is_empty() {
        return r;
    }
    // Map each step to the range of constraint IDs it produces.
    let mut step_ranges: Vec<(usize, usize)> = Vec::with_capacity(r.steps.len());
    let mut cur = base_len;
    for s in &r.steps {
        let count = if matches!(s, Step::Define { .. }) {
            2
        } else {
            1
        };
        step_ranges.push((cur, cur + count));
        cur += count;
    }
    let after_steps = cur;

    // Collect all constraint IDs in `[base_len, after_steps)` referenced in `r.end`.
    let mut used_ids = vec![false; after_steps - base_len];
    mark_end_refs(&r.end, base_len, after_steps, &mut used_ids);

    // Propagate backwards through `r.steps`.
    let mut keep_step = vec![false; r.steps.len()];
    for i in (0..r.steps.len()).rev() {
        let (lo, hi) = step_ranges[i];
        if (lo..hi).any(|id| used_ids[id - base_len]) {
            keep_step[i] = true;
            match &r.steps[i] {
                Step::Combine { a, b, .. } => {
                    if *a >= base_len && *a < after_steps {
                        used_ids[*a - base_len] = true;
                    }
                    if *b >= base_len && *b < after_steps {
                        used_ids[*b - base_len] = true;
                    }
                }
                Step::Divide { from, .. } => {
                    if *from >= base_len && *from < after_steps {
                        used_ids[*from - base_len] = true;
                    }
                }
                Step::Define { .. } => {}
            }
        }
    }
    if keep_step.iter().all(|&k| k) {
        return r;
    }

    // Build remapping for `[base_len, after_steps)` and shift for `>= after_steps`.
    let mut remap = vec![0usize; after_steps - base_len];
    let mut new_cur = base_len;
    let mut new_steps = Vec::new();
    for (i, step) in r.steps.into_iter().enumerate() {
        if !keep_step[i] {
            continue;
        }
        let (lo, hi) = step_ranges[i];
        let map = |id: usize| -> usize {
            if id < base_len {
                id
            } else {
                remap[id - base_len]
            }
        };
        let mapped_step = match step {
            Step::Combine { a, wa, b, wb } => Step::Combine {
                a: map(a),
                wa,
                b: map(b),
                wb,
            },
            Step::Divide { from, by } => Step::Divide {
                from: map(from),
                by,
            },
            Step::Define { var, expr } => Step::Define { var, expr },
        };
        new_steps.push(mapped_step);
        for id in lo..hi {
            remap[id - base_len] = new_cur;
            new_cur += 1;
        }
    }
    let removed = after_steps - new_cur;
    let mut end = r.end;
    remap_end(&mut end, base_len, after_steps, &remap, removed);
    Refutation {
        steps: new_steps,
        end,
    }
}

fn mark_refutation_refs(r: &Refutation, lo: usize, hi: usize, used: &mut [bool]) {
    for s in &r.steps {
        match s {
            Step::Combine { a, b, .. } => {
                if *a >= lo && *a < hi {
                    used[*a - lo] = true;
                }
                if *b >= lo && *b < hi {
                    used[*b - lo] = true;
                }
            }
            Step::Divide { from, .. } => {
                if *from >= lo && *from < hi {
                    used[*from - lo] = true;
                }
            }
            Step::Define { .. } => {}
        }
    }
    mark_end_refs(&r.end, lo, hi, used);
}

fn mark_end_refs(end: &End, lo: usize, hi: usize, used: &mut [bool]) {
    match end {
        End::False(id) => {
            if *id >= lo && *id < hi {
                used[*id - lo] = true;
            }
        }
        End::Or { branches, .. } => {
            for b in branches {
                mark_refutation_refs(b, lo, hi, used);
            }
        }
        End::Split { pos, neg, .. } => {
            mark_refutation_refs(pos, lo, hi, used);
            mark_refutation_refs(neg, lo, hi, used);
        }
    }
}

fn remap_id(id: &mut usize, lo: usize, hi: usize, remap: &[usize], removed: usize) {
    if *id >= hi {
        *id -= removed;
    } else if *id >= lo {
        *id = remap[*id - lo];
    }
}

fn remap_refutation(r: &mut Refutation, lo: usize, hi: usize, remap: &[usize], removed: usize) {
    for s in &mut r.steps {
        match s {
            Step::Combine { a, b, .. } => {
                remap_id(a, lo, hi, remap, removed);
                remap_id(b, lo, hi, remap, removed);
            }
            Step::Divide { from, .. } => {
                remap_id(from, lo, hi, remap, removed);
            }
            Step::Define { .. } => {}
        }
    }
    remap_end(&mut r.end, lo, hi, remap, removed);
}

fn remap_end(end: &mut End, lo: usize, hi: usize, remap: &[usize], removed: usize) {
    match end {
        End::False(id) => remap_id(id, lo, hi, remap, removed),
        End::Or { branches, .. } => {
            for b in branches {
                remap_refutation(b, lo, hi, remap, removed);
            }
        }
        End::Split { pos, neg, .. } => {
            remap_refutation(pos, lo, hi, remap, removed);
            remap_refutation(neg, lo, hi, remap, removed);
        }
    }
}

/// The constraints that bound `v` from below, those that bound it from
/// above, and those that do not mention it.
fn split(cs: &[Con], v: usize) -> (Vec<Con>, Vec<Con>, Vec<Con>) {
    let (mut lowers, mut uppers, mut others) = (Vec::new(), Vec::new(), Vec::new());
    for con in cs {
        match con.co.get(&v) {
            Some(k) if *k > 0 => lowers.push(con.clone()),
            Some(_) => uppers.push(con.clone()),
            None => others.push(con.clone()),
        }
    }
    (lowers, uppers, others)
}

/// What each lower bound and each upper bound of `v` say of the rest, once
/// `v` is left out (real shadow), recording each `Combine` node.
fn pairs(
    lowers: &[Con],
    uppers: &[Con],
    v: usize,
    base_len: usize,
    nodes: &mut Vec<Node>,
) -> Res<Vec<Con>> {
    let mut out = Vec::new();
    for lower in lowers {
        for upper in uppers {
            let (a, b) = (lower.co[&v], -upper.co[&v]);
            let id = push_node(
                nodes,
                base_len,
                Node::Combine {
                    a: lower.id,
                    wa: b,
                    b: upper.id,
                    wb: a,
                },
            );
            let mut con = Con {
                co: BTreeMap::new(),
                c: add(mul(b, lower.c)?, mul(a, upper.c)?)?,
                id,
            };
            for (w, k) in &lower.co {
                if *w != v {
                    let entry = con.co.entry(*w).or_insert(0);
                    *entry = add(*entry, mul(b, *k)?)?;
                }
            }
            for (w, k) in &upper.co {
                if *w != v {
                    let entry = con.co.entry(*w).or_insert(0);
                    *entry = add(*entry, mul(a, *k)?)?;
                }
            }
            out.push(con);
        }
    }
    Ok(out)
}

/// Dark shadow pairs without proof nodes, used only for the fast SAT check
/// before building a split proof.
fn dark_pairs_plain(lowers: &[Con], uppers: &[Con], v: usize) -> Res<Vec<Con>> {
    let mut out = Vec::new();
    for lower in lowers {
        for upper in uppers {
            let (a, b) = (lower.co[&v], -upper.co[&v]);
            let mut con = Con {
                co: BTreeMap::new(),
                c: sub(add(mul(b, lower.c)?, mul(a, upper.c)?)?, mul(a - 1, b - 1)?)?,
                id: 0,
            };
            for (w, k) in &lower.co {
                if *w != v {
                    let entry = con.co.entry(*w).or_insert(0);
                    *entry = add(*entry, mul(b, *k)?)?;
                }
            }
            for (w, k) in &upper.co {
                if *w != v {
                    let entry = con.co.entry(*w).or_insert(0);
                    *entry = add(*entry, mul(a, *k)?)?;
                }
            }
            out.push(con);
        }
    }
    Ok(out)
}

/// Fast satisfiability-only Omega check used solely to short-circuit when the
/// dark shadow is satisfiable (so no proof exists).
fn feasible_bool(mut cs: Vec<Con>) -> Res<bool> {
    let mut dummy_nodes = Vec::new();
    let mut key_buf: Vec<(usize, i128)> = Vec::new();
    let mut opp_buf: Vec<(usize, i128)> = Vec::new();
    loop {
        let mut kept_map: crate::hash::Map<Vec<(usize, i128)>, usize> = crate::hash::Map::default();
        let mut kept_list: Vec<Con> = Vec::with_capacity(cs.len());
        for mut con in cs {
            con.co.retain(|_, k| *k != 0);
            let mut g = 0i128;
            for &k in con.co.values() {
                if k == 1 || k == -1 {
                    g = 1;
                    break;
                }
                g = gcd(g, k);
                if g == 1 {
                    break;
                }
            }
            if g == 0 {
                if con.c < 0 {
                    return Ok(false);
                }
                continue;
            }
            if g > 1 {
                for k in con.co.values_mut() {
                    *k /= g;
                }
                con.c = con.c.div_euclid(g);
            }
            key_buf.clear();
            key_buf.extend(con.co.iter().map(|(&v, &k)| (v, k)));
            if let Some(&idx) = kept_map.get(&key_buf) {
                if con.c < kept_list[idx].c {
                    kept_list[idx] = con;
                }
            } else {
                let idx = kept_list.len();
                kept_list.push(con);
                kept_map.insert(key_buf.clone(), idx);
            }
        }
        let mut equation: Option<(usize, usize)> = None;
        let mut equation_min: Option<i128> = None;
        for (idx, con) in kept_list.iter().enumerate() {
            opp_buf.clear();
            opp_buf.extend(con.co.iter().map(|(&v, &k)| (v, -k)));
            if let Some(&other_idx) = kept_map.get(&opp_buf) {
                if other_idx < idx {
                    continue;
                }
                let other = &kept_list[other_idx];
                match add(con.c, other.c)? {
                    s if s < 0 => return Ok(false),
                    0 => {
                        let smallest = con.co.values().map(|k| k.abs()).min();
                        if equation_min.is_none() || smallest < equation_min {
                            equation_min = smallest;
                            equation = Some((idx, other_idx));
                        }
                    }
                    _ => {}
                }
            }
        }
        cs = kept_list;
        if let Some((i_pos, i_neg)) = equation {
            let eq_pos = cs[i_pos].clone();
            let eq_neg = cs[i_neg].clone();
            let mut max_v = cs
                .iter()
                .chain([&eq_pos])
                .flat_map(|c| c.co.keys().copied())
                .max()
                .map_or(0, |v| v + 1);
            let dummy_goal = Formula::And(Vec::new());
            let mut f = Fresh {
                facts: &[],
                goal: &dummy_goal,
                next: Some(max_v),
            };
            cs = solve_equation(cs, &eq_pos, &eq_neg, 0, &mut dummy_nodes, &mut f)?;
            max_v = f.next.unwrap_or(max_v);
            let _ = max_v;
            continue;
        }
        let mut vars: Vec<usize> = cs.iter().flat_map(|c| c.co.keys().copied()).collect();
        vars.sort_unstable();
        vars.dedup();
        if vars.is_empty() {
            return Ok(true);
        }
        let one_sided = vars.iter().copied().find(|v| {
            let (mut below, mut above) = (false, false);
            for con in &cs {
                match con.co.get(v) {
                    Some(k) if *k > 0 => below = true,
                    Some(_) => above = true,
                    None => {}
                }
            }
            !(below && above)
        });
        if let Some(v) = one_sided {
            cs.retain(|c| !c.co.contains_key(&v));
            continue;
        }
        let mut best: Option<(bool, usize, usize)> = None;
        for v in &vars {
            let (mut lowers, mut uppers) = (0usize, 0usize);
            let (mut lower_unit, mut upper_unit) = (true, true);
            for con in &cs {
                match con.co.get(v) {
                    Some(k) if *k > 0 => {
                        lowers += 1;
                        lower_unit &= *k == 1;
                    }
                    Some(k) => {
                        uppers += 1;
                        upper_unit &= *k == -1;
                    }
                    None => {}
                }
            }
            let candidate = (!(lower_unit || upper_unit), lowers * uppers, *v);
            if best.is_none_or(|b| candidate < b) {
                best = Some(candidate);
            }
        }
        let (inexact, _, v) = best.expect("a variable");
        let (lowers, uppers, others) = split(&cs, v);
        let real = pairs(&lowers, &uppers, v, 0, &mut dummy_nodes)?;
        if !inexact {
            cs = [others, real].concat();
            continue;
        }
        if !feasible_bool([others.clone(), real].concat())? {
            return Ok(false);
        }
        let dark = dark_pairs_plain(&lowers, &uppers, v)?;
        if feasible_bool([others, dark].concat())? {
            return Ok(true);
        }
        let widest = uppers.iter().map(|u| -u.co[&v]).max().expect("an upper");
        for lower in &lowers {
            let a = lower.co[&v];
            let most = sub(sub(mul(a, widest)?, a)?, widest)? / widest;
            let mut i = 0;
            while i <= most {
                let mut up = lower.clone();
                up.c = sub(up.c, i)?;
                let mut down = Con {
                    co: BTreeMap::new(),
                    c: neg(up.c)?,
                    id: 0,
                };
                for (w, k) in &up.co {
                    down.co.insert(*w, neg(*k)?);
                }
                let mut all = cs.clone();
                all.push(up);
                all.push(down);
                if feasible_bool(all)? {
                    return Ok(true);
                }
                i += 1;
            }
        }
        return Ok(false);
    }
}

/// The constraints with the equation `eq_pos = 0` (`eq_pos >= 0` and `eq_neg = -eq_pos >= 0`)
/// used to leave a variable out, recording every derivation node.
fn solve_equation(
    cs: Vec<Con>,
    eq_pos: &Con,
    eq_neg: &Con,
    base_len: usize,
    nodes: &mut Vec<Node>,
    fresh: &mut Fresh,
) -> Res<Vec<Con>> {
    // A variable whose number is 1 or -1 is the sum of the others.
    if let Some((&v, &a)) = eq_pos.co.iter().find(|(_, k)| k.abs() == 1) {
        let mut by_co = BTreeMap::new();
        let by_c = mul(-a, eq_pos.c)?;
        for (&w, &k) in &eq_pos.co {
            if w != v {
                by_co.insert(w, mul(-a, k)?);
            }
        }
        let mut out = Vec::with_capacity(cs.len());
        for mut con in cs {
            if let Some(k) = con.co.remove(&v) {
                for (&w, &n) in &by_co {
                    let entry = con.co.entry(w).or_insert(0);
                    *entry = add(*entry, mul(k, n)?)?;
                }
                con.c = add(con.c, mul(k, by_c)?)?;
                // `con' = con + (-k * a) * eq_pos`.
                let w = mul(neg(k)?, a)?;
                con.id = if w > 0 {
                    push_node(
                        nodes,
                        base_len,
                        Node::Combine {
                            a: con.id,
                            wa: 1,
                            b: eq_pos.id,
                            wb: w,
                        },
                    )
                } else {
                    push_node(
                        nodes,
                        base_len,
                        Node::Combine {
                            a: con.id,
                            wa: 1,
                            b: eq_neg.id,
                            wb: neg(w)?,
                        },
                    )
                };
            }
            out.push(con);
        }
        return Ok(out);
    }
    // Otherwise a fresh variable `sigma` is introduced so that the numbers of
    // the equation get smaller, as Pugh describes.
    let (&k, &a) = eq_pos
        .co
        .iter()
        .min_by_key(|(v, a)| (a.abs(), **v))
        .expect("a variable");
    let m = add(a.checked_abs().ok_or(Overflow)?, 1)?;
    let sigma = fresh.alloc();
    let s = a.signum();
    let two_m = mul(2, m)?;
    let quot = |n: i128| -> Res<i128> { Ok(add(mul(2, n)?, m)?.div_euclid(two_m)) };
    let hat = |n: i128| -> Res<i128> { sub(n, mul(m, quot(n)?)?) };

    // Define `sigma = -s * k - sum_{w != k} quot(n_w) * w - quot(c)`.
    let mut def_terms = BTreeMap::new();
    def_terms.insert(k, -s);
    for (&w, &n) in &eq_pos.co {
        if w != k {
            let q = neg(quot(n)?)?;
            if q != 0 {
                def_terms.insert(w, q);
            }
        }
    }
    let def_expr = Lin {
        terms: def_terms,
        constant: neg(quot(eq_pos.c)?)?,
    };
    let def_pos = push_node(
        nodes,
        base_len,
        Node::DefinePos {
            var: sigma,
            expr: def_expr,
        },
    );
    let def_neg = push_node(nodes, base_len, Node::DefineNeg { def_pos });

    // `by - k = m * def_neg + eq_pos` (when s == 1) or `m * def_pos + eq_neg` (when s == -1),
    // and `k - by` is the opposite combination.
    let (by_minus_k, k_minus_by) = if s == 1 {
        (
            push_node(
                nodes,
                base_len,
                Node::Combine {
                    a: def_neg,
                    wa: m,
                    b: eq_pos.id,
                    wb: 1,
                },
            ),
            push_node(
                nodes,
                base_len,
                Node::Combine {
                    a: def_pos,
                    wa: m,
                    b: eq_neg.id,
                    wb: 1,
                },
            ),
        )
    } else {
        (
            push_node(
                nodes,
                base_len,
                Node::Combine {
                    a: def_pos,
                    wa: m,
                    b: eq_neg.id,
                    wb: 1,
                },
            ),
            push_node(
                nodes,
                base_len,
                Node::Combine {
                    a: def_neg,
                    wa: m,
                    b: eq_pos.id,
                    wb: 1,
                },
            ),
        )
    };

    let mut by_co = BTreeMap::new();
    let by_c = mul(s, hat(eq_pos.c)?)?;
    by_co.insert(sigma, mul(-s, m)?);
    for (&w, &n) in &eq_pos.co {
        if w != k {
            by_co.insert(w, mul(s, hat(n)?)?);
        }
    }

    let mut out = Vec::with_capacity(cs.len());
    for mut con in cs {
        if let Some(ck) = con.co.remove(&k) {
            for (&w, &n) in &by_co {
                let entry = con.co.entry(w).or_insert(0);
                *entry = add(*entry, mul(ck, n)?)?;
            }
            con.c = add(con.c, mul(ck, by_c)?)?;
            con.id = if ck > 0 {
                push_node(
                    nodes,
                    base_len,
                    Node::Combine {
                        a: con.id,
                        wa: 1,
                        b: by_minus_k,
                        wb: ck,
                    },
                )
            } else {
                push_node(
                    nodes,
                    base_len,
                    Node::Combine {
                        a: con.id,
                        wa: 1,
                        b: k_minus_by,
                        wb: neg(ck)?,
                    },
                )
            };
        }
        out.push(con);
    }
    Ok(out)
}
