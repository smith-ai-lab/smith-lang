//! Checks `loop` expressions (over a range, over a value via `Iterate`, or
//! open-ended with optional `decreases`) and `break`.

use super::*;

impl<'a> Typed<'a> {
    /// The copy of the `each` that a `loop` over a value runs, where `env`
    /// stands for the type parameters of the definition it is written in, or
    /// none when the value's type is still unknown.
    pub(super) fn each_of(&self, o: &Over, env: &[Ty]) -> Option<Instance> {
        if o.take.is_some() {
            return None;
        }
        let walked = as_read(&self.type_of(&o.value, env), &Ty::List(vec![Ty::Unknown]));
        let defs = self.defs;
        defs.try_chosen(defs.iterate, 0, vec![walked, Ty::Unknown], Vec::new())
            .map(|(instance, _)| instance)
    }
}

impl<'a> Checker<'a> {
    /// Checks `break`, which must sit inside a `loop` of the current function
    /// or lambda.
    pub(super) fn break_expr(&mut self, body: &Body<'a>, pos: Pos) -> Ty {
        if body.loops == 0 {
            let message = if body.outer_loops == 0 {
                "`break` is outside a `loop`, so there is nothing for it to end"
            } else {
                "`break` is inside a lambda, which cannot end a `loop` outside it"
            };
            self.errors.push(Error::new(pos, message));
        }
        Ty::Nothing
    }

    /// Checks a `loop`, which gives nothing. Over a range, its body runs once
    /// for each whole number from the first end up to but not including the
    /// second, and `arith` knows that in it. Over a list, it runs once for
    /// each element, in order. Open-ended, it runs until a `break`, and its
    /// function carries `diverge`.
    pub(super) fn loop_expr(&mut self, body: &mut Body<'a>, l: &Loop) -> Ty {
        let counter = match &l.range {
            Some(r) => Some((r, self.range_type(body, r))),
            None => {
                if l.decreases.is_none() && l.over.is_none() {
                    self.needs_named(body, "Diverge", l.pos, "an open-ended `loop`");
                }
                None
            }
        };
        let mut passes = (0, None);
        let element = l.over.as_ref().map(|o| {
            let (element, most) = self.element_type(body, o);
            passes = most;
            (o, element)
        });
        if let Some(r) = &l.range {
            passes = self.range_rounds(body, r);
        }
        if let Some(solve) = self.solve.as_mut()
            && !matches!(body.numbers, Numbers::Finding(_))
        {
            solve.passes.insert(l.pos, passes);
        }
        let measure = l.decreases.as_ref();
        if let Some(e) = measure {
            let gives = self.measure_type(body, e);
            if !matches!(gives, Ty::Int(_) | Ty::Unknown | Ty::Flex(_)) {
                let given = self.defs.describe(&gives, body.scope);
                self.errors.push(Error::new(
                    e.pos(),
                    format!("`decreases` is a whole number, and this is {given}"),
                ));
            }
        }
        let assigned = self.assigned_vars(body, &[&l.body]);
        let outer = body.names.len();
        let vars = body.vars.len();
        let known = body.facts.mark();
        let named_range = l.range.as_ref().filter(|r| r.name != "_");
        // The ends of a range are worked out once, when the loop starts, so
        // what they say is about the values before any round begins.
        if let Some((r, ty)) = counter {
            if r.name != "_" {
                if body.names.iter().any(|(n, _)| n == &r.name) {
                    self.errors.push(self.defined_twice(body, &r.name, r.pos));
                }
                body.names.push((r.name.clone(), ty));
            }
            // An invariant is about the counter and the names outside.
            self.invariant = true;
            for invariant in &l.invariants {
                self.condition(body, invariant);
            }
            self.invariant = false;
            self.range_ordered(body, r);
            self.invariants_before(body, l, named_range);
            if r.name != "_" {
                self.assume_range(body, r);
            }
        }
        if let Some((o, ty)) = element {
            // An invariant of a loop over a value is about the names outside
            // it, as the element is not one before the first pass.
            self.invariant = true;
            for invariant in &l.invariants {
                self.condition(body, invariant);
            }
            self.invariant = false;
            self.invariants_before(body, l, None);
            if o.name != "_" {
                if body.names.iter().any(|(n, _)| n == &o.name) {
                    self.errors.push(self.defined_twice(body, &o.name, o.pos));
                }
                body.names.push((o.name.clone(), ty));
                // Each element of a list or a slice is a part of it.
                if matches!(
                    self.types.get(&addr(&o.value)),
                    Some(Ty::List(_) | Ty::Slice(_))
                ) && let Some(k) = self.whole_or_part(body, &o.value)
                {
                    body.parts.push((body.names.len() - 1, k));
                }
            }
        }
        self.begin_round(body, &assigned);
        self.assume_invariants(body, l);
        let start = (!body.skip_proofs)
            .then(|| measure.and_then(|e| self.measure_of(body, std::slice::from_ref(e), &[])))
            .flatten();
        body.loops += 1;
        self.rounds.push(passes.1);
        if let End::Value(gives, value) = self.block(body, &l.body, &Want::Unused) {
            self.dropped(body, value, &gives);
        }
        self.rounds.pop();
        body.loops -= 1;
        if let (Some(e), Some(start)) = (measure, &start) {
            self.decreased(body, l, e, start);
        }
        self.invariants_after_pass(body, l, named_range);
        body.truncate_names(outer);
        body.vars.truncate(vars);
        body.facts.reset(&known);
        self.forget(body, &assigned);
        self.invariants_after_loop(body, l, named_range, &assigned);
        Ty::Nothing
    }

    /// Checks the value a `loop` runs over, which is of a type that
    /// implements `Iterate`, and gives the type of its elements. A text is
    /// read as its bytes. The value is worked out once, when the loop starts,
    /// so assigning a `mut` it was read from changes nothing about which
    /// elements the loop gives.
    fn element_type(&mut self, body: &mut Body<'a>, o: &Over) -> (Ty, infer::Passes) {
        let given = self.expr(body, &o.value, &Want::Any);
        if given.unknown() {
            return (Ty::Unknown, (0, None));
        }
        let rounds = self.over_rounds(body, o, &given);
        (self.element_of(body, o, given), rounds)
    }

    /// The type of the elements a `loop` runs over.
    fn element_of(&mut self, body: &mut Body<'a>, o: &Over, given: Ty) -> Ty {
        let defs = self.defs;
        if o.take.is_some() {
            return match given {
                Ty::List(mut of) => of.pop().unwrap_or(Ty::Unknown),
                other => {
                    let mut error = Error::new(
                        o.value.pos(),
                        format!(
                            "`loop ... in take` needs a `List`, and this is {}",
                            defs.describe(&other, body.scope)
                        ),
                    );
                    error.fix = Some("take away `take`".to_string());
                    self.errors.push(error);
                    Ty::Unknown
                }
            };
        }
        let walked = as_read(&given, &Ty::List(vec![Ty::Unknown]));
        match defs.find(
            defs.iterate,
            &[walked.clone(), Ty::Unknown],
            body.scope,
            &mut Vec::new(),
        ) {
            Found::Yes(all, _) if all[1] == Ty::Unknown => {
                self.errors.push(Error::new(
                    o.value.pos(),
                    format!(
                        "the bound on {} does not name the element type of `Iterate`",
                        defs.describe(&given, body.scope)
                    ),
                ));
                Ty::Unknown
            }
            Found::Yes(all, _) => all[1].clone(),
            Found::Unknown => Ty::Unknown,
            Found::Two(a, b) => {
                self.errors.push(defs.ambiguous(o.value.pos(), a, b));
                Ty::Unknown
            }
            Found::No => {
                self.errors.push(Error::new(
                    o.value.pos(),
                    format!(
                        "there is no implementation of `Iterate` for {}, so a `loop` cannot \
                         run over it",
                        defs.describe(&given, body.scope)
                    ),
                ));
                Ty::Unknown
            }
        }
    }

    /// Checks the two ends of a range, which are whole numbers of one type,
    /// and gives that type, which each number of the range has.
    fn range_type(&mut self, body: &mut Body<'a>, r: &Range) -> Ty {
        let defs = self.defs;
        // Two literals are one number, whose type the uses of the counter
        // decide, as for a literal bound to a name.
        if flexible(&r.from) && flexible(&r.to) {
            match &mut body.numbers {
                Numbers::Off => {}
                Numbers::Finding(places) => {
                    places.push(r.from.pos());
                    let at = places.len() - 1;
                    self.expr(body, &r.from, &Want::Ty(Ty::Unknown));
                    self.expr(body, &r.to, &Want::Ty(Ty::Unknown));
                    return Ty::Flex(at);
                }
                Numbers::Decided(decided) => {
                    let (int, by) = decided[&r.from.pos()];
                    // The counter reaches the end when the loop stops, so its
                    // type holds every value from the first end to the second,
                    // the end included, whatever its uses ask of it.
                    let ends = flexible_range(&r.from)
                        .and_then(|a| flexible_range(&r.to).and_then(|b| a.hull(b)));
                    let (chosen, by) = match ends {
                        Some(span) if !int.holds(span) => (span, None),
                        _ => (int, by),
                    };
                    self.deciding = by;
                    let target = Ty::Int(chosen);
                    let from = self.expr(body, &r.from, &Want::Ty(target.clone()));
                    let to = self.expr(body, &r.to, &Want::Ty(target.clone()));
                    self.expect(body, &r.from, &from, &target);
                    self.expect(body, &r.to, &to, &target);
                    self.deciding = None;
                    if r.name != "_" {
                        if by.is_some() {
                            body.decided.insert(r.name.clone(), (chosen, by));
                        } else {
                            body.decided.remove(&r.name);
                        }
                    }
                    return target;
                }
            }
        }
        let (l, e) = match (flexible(&r.from), flexible(&r.to)) {
            (true, false) => {
                let e = self.expr(body, &r.to, &Want::Any);
                let side = Self::end_want(&e, &r.from);
                (self.expr(body, &r.from, &side), e)
            }
            (false, true) => {
                let l = self.expr(body, &r.from, &Want::Any);
                let side = Self::end_want(&l, &r.to);
                let e = self.expr(body, &r.to, &side);
                (l, e)
            }
            (_, _) => (
                self.expr(body, &r.from, &Want::Any),
                self.expr(body, &r.to, &Want::Any),
            ),
        };
        match (&l, &e) {
            (Ty::Unknown, _) | (_, Ty::Unknown) => Ty::Unknown,
            (Ty::Int(a), Ty::Int(b)) if a == b => l.clone(),
            // Ends of two ranges are each taken as a `Nat`, as a `Nat` is an
            // end beside any of them, where each is shown to fit.
            (Ty::Int(a), Ty::Int(b))
                if (!a.signed() && !b.signed()) || *a == Int::U64 || *b == Int::U64 =>
            {
                let nat = Ty::Int(Int::U64);
                self.expect(body, &r.from, &l, &nat);
                self.expect(body, &r.to, &e, &nat);
                nat
            }
            (Ty::Int(a), Ty::Int(b)) => {
                self.errors.push(Error::new(
                    r.to.pos(),
                    format!(
                        "the two ends of a range need to be of one type, and the first is `{}` \
                         where the second is `{}`",
                        a.name(),
                        b.name()
                    ),
                ));
                Ty::Unknown
            }
            (Ty::Flex(_) | Ty::Int(_), Ty::Flex(_) | Ty::Int(_)) => {
                use_at(r.pos);
                if !flex_pair(&l, &e) {
                    unreachable!("a number and a number")
                }
                if matches!(l, Ty::Flex(_)) && matches!(e, Ty::Flex(_)) {
                    l.clone()
                } else if matches!(l, Ty::Flex(_)) {
                    e.clone()
                } else {
                    l.clone()
                }
            }
            (a, b) => {
                let other = if matches!(a, Ty::Int(_) | Ty::Flex(_)) {
                    b
                } else {
                    a
                };
                let given = defs.describe(other, body.scope);
                self.errors.push(Error::new(
                    r.from.pos(),
                    format!(
                        "a `loop` runs over whole numbers, and an end of this range is {given}"
                    ),
                ));
                Ty::Unknown
            }
        }
    }
}
