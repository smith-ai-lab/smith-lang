//! Kernel checker for linear integer arithmetic proofs (`arith`).
//!
//! A formula is built from linear inequalities `sum_i a_i * x_i + c >= 0`
//! joined with `and` and `or`. A goal follows from a list of facts when
//! assuming the facts together with the negation of the goal leads to a
//! contradiction (`0 + c >= 0` with `c < 0`).
//!
//! The kernel does no search and runs no solver: it replays each explicit
//! deduction step (`Combine`, `Divide`, `Define`) and each case split (`Or`,
//! `Split`) and verifies every arithmetic side condition with checked `i128`
//! arithmetic.

use std::collections::BTreeMap;

/// A sum of variables, each times a whole number, plus a whole number:
/// `sum_i terms[i] * x_i + constant`.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Lin {
    pub terms: BTreeMap<usize, i128>,
    pub constant: i128,
}

impl Lin {
    /// A sum with every part negated, or none when a number is too large.
    pub fn negated(&self) -> Option<Lin> {
        let mut out = Lin {
            terms: BTreeMap::new(),
            constant: self.constant.checked_neg()?,
        };
        for (v, k) in &self.terms {
            out.terms.insert(*v, k.checked_neg()?);
        }
        Some(out)
    }
}

/// What a fact or a goal says.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Formula {
    /// The sum is at least zero.
    Ge(Lin),
    /// Every one holds. `And(vec![])` is true.
    And(Vec<Formula>),
    /// One holds at least. `Or(vec![])` is false.
    Or(Vec<Formula>),
}

impl Formula {
    /// What a formula says is not so, or none when a number is too large.
    pub fn not(&self) -> Option<Formula> {
        Some(match self {
            Formula::Ge(l) => {
                let mut l = l.negated()?;
                l.constant = l.constant.checked_sub(1)?;
                Formula::Ge(l)
            }
            Formula::And(items) => {
                Formula::Or(items.iter().map(Formula::not).collect::<Option<_>>()?)
            }
            Formula::Or(items) => {
                Formula::And(items.iter().map(Formula::not).collect::<Option<_>>()?)
            }
        })
    }
}

/// A single linear or integer-rounding deduction step.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Step {
    /// Positive linear combination of two known constraints:
    /// `wa * constraints[a] + wb * constraints[b] >= 0`, with `wa > 0` and `wb > 0`.
    Combine {
        a: usize,
        wa: i128,
        b: usize,
        wb: i128,
    },
    /// Gomory-Chvátal integer rounding of a known constraint:
    /// divides every variable coefficient of `constraints[from]` by `by > 1`
    /// (requiring exact divisibility) and replaces the constant with `c.div_euclid(by)`.
    Divide { from: usize, by: i128 },
    /// Introduces a fresh integer variable `var = expr`, pushing two constraints:
    /// `var - expr >= 0` followed by `-var + expr >= 0`.
    Define { var: usize, expr: Lin },
}

/// How a refutation closes after its linear steps.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum End {
    /// Constraint `id` has all zero variable coefficients and `constant < 0`.
    False(usize),
    /// Case split on a known disjunction `disjunctions[index]`.
    Or {
        index: usize,
        branches: Vec<Refutation>,
    },
    /// Integer excluded-middle split: `pos` assumes `lin >= 0`, `neg` assumes `-lin - 1 >= 0`.
    Split {
        lin: Lin,
        pos: Box<Refutation>,
        neg: Box<Refutation>,
    },
}

/// A proof that a set of linear integer formulas is unsatisfiable.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Refutation {
    pub steps: Vec<Step>,
    pub end: End,
}

/// A constraint in the kernel's active context: borrowed from the input
/// formulas where possible so assuming facts allocates nothing.
enum Entry<'a> {
    Borrowed(&'a Lin),
    Owned(Lin),
}

impl Entry<'_> {
    fn as_lin(&self) -> &Lin {
        match self {
            Entry::Borrowed(l) => l,
            Entry::Owned(l) => l,
        }
    }
}

/// Checks that `proof` proves `facts => goal`.
pub fn check(facts: &[Formula], goal: &Formula, proof: &Refutation) -> Result<(), String> {
    let denied = goal
        .not()
        .ok_or_else(|| "cannot negate goal: integer overflow".to_string())?;
    let mut state = State {
        facts,
        goal,
        constraints: Vec::new(),
        disjunctions: Vec::new(),
        next_fresh: None,
    };
    for f in facts {
        state.assume(f);
    }
    state.assume(&denied);
    state.check_refutation(proof)
}

struct State<'a> {
    facts: &'a [Formula],
    goal: &'a Formula,
    constraints: Vec<Entry<'a>>,
    disjunctions: Vec<&'a [Formula]>,
    /// Lazily computed upper bound on all variable IDs in `facts`, `goal`, and
    /// active splits; computed only if a `Step::Define` is executed.
    next_fresh: Option<usize>,
}

impl<'a> State<'a> {
    fn assume(&mut self, f: &'a Formula) {
        match f {
            Formula::Ge(l) => self.constraints.push(Entry::Borrowed(l)),
            Formula::And(items) => {
                for item in items {
                    self.assume(item);
                }
            }
            Formula::Or(items) => self.disjunctions.push(items),
        }
    }

    fn fresh_floor(&mut self) -> Result<usize, String> {
        if let Some(floor) = self.next_fresh {
            return Ok(floor);
        }
        let mut max_var: Option<usize> = None;
        for f in self.facts {
            max_var_formula(f, &mut max_var);
        }
        max_var_formula(self.goal, &mut max_var);
        for c in &self.constraints {
            max_var_lin(c.as_lin(), &mut max_var);
        }
        let floor = match max_var {
            None => 0,
            Some(v) => v
                .checked_add(1)
                .ok_or_else(|| "no fresh variable id available".to_string())?,
        };
        self.next_fresh = Some(floor);
        Ok(floor)
    }

    fn check_refutation(&mut self, r: &Refutation) -> Result<(), String> {
        for step in &r.steps {
            self.apply_step(step)?;
        }
        match &r.end {
            End::False(id) => {
                let con = self
                    .constraints
                    .get(*id)
                    .ok_or_else(|| format!("constraint {id} out of range"))?
                    .as_lin();
                if con.terms.values().any(|&k| k != 0) {
                    return Err(format!("constraint {id} still has non-zero variables"));
                }
                if con.constant >= 0 {
                    return Err(format!(
                        "constraint {id} is not a contradiction: {} >= 0",
                        con.constant
                    ));
                }
                Ok(())
            }
            End::Or { index, branches } => {
                let items = *self
                    .disjunctions
                    .get(*index)
                    .ok_or_else(|| format!("disjunction {index} out of range"))?;
                if branches.len() != items.len() {
                    return Err(format!(
                        "disjunction {index} has {} branches, proof gave {}",
                        items.len(),
                        branches.len()
                    ));
                }
                for (disjunct, branch) in items.iter().zip(branches) {
                    let c_mark = self.constraints.len();
                    let d_mark = self.disjunctions.len();
                    let f_mark = self.next_fresh;
                    self.assume(disjunct);
                    let res = self.check_refutation(branch);
                    self.constraints.truncate(c_mark);
                    self.disjunctions.truncate(d_mark);
                    self.next_fresh = f_mark;
                    res?;
                }
                Ok(())
            }
            End::Split { lin, pos, neg } => {
                let mut neg_lin = lin
                    .negated()
                    .ok_or_else(|| "overflow negating split expression".to_string())?;
                neg_lin.constant = neg_lin
                    .constant
                    .checked_sub(1)
                    .ok_or_else(|| "overflow in split negation".to_string())?;

                // Positive branch: `lin >= 0`.
                let c_mark = self.constraints.len();
                let d_mark = self.disjunctions.len();
                let f_mark = self.next_fresh;
                if let Some(floor) = &mut self.next_fresh {
                    let mut max_v = None;
                    max_var_lin(lin, &mut max_v);
                    if let Some(v) = max_v {
                        let next = v
                            .checked_add(1)
                            .ok_or_else(|| "overflow in split variable id".to_string())?;
                        *floor = (*floor).max(next);
                    }
                }
                self.constraints.push(Entry::Owned(lin.clone()));
                let pos_res = self.check_refutation(pos);
                self.constraints.truncate(c_mark);
                self.disjunctions.truncate(d_mark);
                self.next_fresh = f_mark;
                pos_res?;

                // Negative branch: `-lin - 1 >= 0`.
                if let Some(floor) = &mut self.next_fresh {
                    let mut max_v = None;
                    max_var_lin(&neg_lin, &mut max_v);
                    if let Some(v) = max_v {
                        let next = v
                            .checked_add(1)
                            .ok_or_else(|| "overflow in split variable id".to_string())?;
                        *floor = (*floor).max(next);
                    }
                }
                self.constraints.push(Entry::Owned(neg_lin));
                let neg_res = self.check_refutation(neg);
                self.constraints.truncate(c_mark);
                self.disjunctions.truncate(d_mark);
                self.next_fresh = f_mark;
                neg_res
            }
        }
    }

    fn apply_step(&mut self, step: &Step) -> Result<(), String> {
        match step {
            Step::Combine { a, wa, b, wb } => {
                if *wa <= 0 || *wb <= 0 {
                    return Err(format!("combine weights must be positive: ({wa}, {wb})"));
                }
                let ca = self
                    .constraints
                    .get(*a)
                    .ok_or_else(|| format!("combine constraint {a} out of range"))?
                    .as_lin();
                let cb = self
                    .constraints
                    .get(*b)
                    .ok_or_else(|| format!("combine constraint {b} out of range"))?
                    .as_lin();
                let mut terms = BTreeMap::new();
                for (&v, &k) in &ca.terms {
                    let prod = wa
                        .checked_mul(k)
                        .ok_or_else(|| "overflow in combine".to_string())?;
                    if prod != 0 {
                        terms.insert(v, prod);
                    }
                }
                for (&v, &k) in &cb.terms {
                    let prod = wb
                        .checked_mul(k)
                        .ok_or_else(|| "overflow in combine".to_string())?;
                    let cur = terms.get(&v).copied().unwrap_or(0);
                    let sum = cur
                        .checked_add(prod)
                        .ok_or_else(|| "overflow in combine".to_string())?;
                    if sum == 0 {
                        terms.remove(&v);
                    } else {
                        terms.insert(v, sum);
                    }
                }
                let ca_c = wa
                    .checked_mul(ca.constant)
                    .ok_or_else(|| "overflow in combine".to_string())?;
                let cb_c = wb
                    .checked_mul(cb.constant)
                    .ok_or_else(|| "overflow in combine".to_string())?;
                let constant = ca_c
                    .checked_add(cb_c)
                    .ok_or_else(|| "overflow in combine".to_string())?;
                self.constraints.push(Entry::Owned(Lin { terms, constant }));
                Ok(())
            }
            Step::Divide { from, by } => {
                if *by <= 1 {
                    return Err(format!("divide divisor must be > 1, got {by}"));
                }
                let con = self
                    .constraints
                    .get(*from)
                    .ok_or_else(|| format!("divide constraint {from} out of range"))?
                    .as_lin();
                let mut terms = BTreeMap::new();
                for (&v, &k) in &con.terms {
                    if k % *by != 0 {
                        return Err(format!("coefficient {k} of v{v} is not divisible by {by}"));
                    }
                    let q = k / *by;
                    if q != 0 {
                        terms.insert(v, q);
                    }
                }
                let constant = con.constant.div_euclid(*by);
                self.constraints.push(Entry::Owned(Lin { terms, constant }));
                Ok(())
            }
            Step::Define { var, expr } => {
                let floor = self.fresh_floor()?;
                if *var < floor {
                    return Err(format!(
                        "defined variable v{var} is not fresh (must be >= {floor})"
                    ));
                }
                if expr.terms.keys().any(|&v| v >= *var) {
                    return Err(format!("definition of v{var} mentions variable >= v{var}"));
                }
                let next = var
                    .checked_add(1)
                    .ok_or_else(|| "defined variable id overflow".to_string())?;
                self.next_fresh = Some(next);
                // `var - expr >= 0`
                let mut pos = expr
                    .negated()
                    .ok_or_else(|| "overflow in define".to_string())?;
                pos.terms.insert(*var, 1);
                // `-var + expr >= 0`
                let mut neg = expr.clone();
                neg.terms.insert(*var, -1);
                self.constraints.push(Entry::Owned(pos));
                self.constraints.push(Entry::Owned(neg));
                Ok(())
            }
        }
    }
}

fn max_var_lin(lin: &Lin, out: &mut Option<usize>) {
    if let Some(&v) = lin.terms.keys().next_back() {
        *out = Some(out.map_or(v, |cur| cur.max(v)));
    }
}

fn max_var_formula(f: &Formula, out: &mut Option<usize>) {
    match f {
        Formula::Ge(l) => max_var_lin(l, out),
        Formula::And(items) | Formula::Or(items) => {
            for item in items {
                max_var_formula(item, out);
            }
        }
    }
}
