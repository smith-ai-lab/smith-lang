//! Checks functions, calls, and lambdas: a function's signature, parameters,
//! and defaults, what it returns, a call and its arguments, a lambda, a
//! function used as a value, and calls that close a cycle.

use super::*;

impl<'a> Checker<'a> {
    /// At a call of a function from itself, `arith` must prove that the
    /// measure of its `decreases`, worked out from the arguments, is not below
    /// zero and is smaller than the measure now. A call that is not the last
    /// thing the function does keeps a frame, in the memory of `alloc`, so the
    /// function must carry `alloc`. Every call of a function that has no
    /// `decreases` is refused where `recursion` looks for them, and is not
    /// looked at here.
    ///
    /// A call of another function that has a `decreases` is held to the same
    /// rule, with the measure the callee states, and the goal that cannot be
    /// proven is kept: it is a mistake only when the callee calls the function
    /// back, as `recursion` finds.
    pub(super) fn call_decreases(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        callee: usize,
        sig: &Signature,
    ) {
        let defs = self.defs;
        let Some(own) = body.f else { return };
        let target = &*defs.file.functions[callee];
        let itself = std::ptr::eq(own, target);
        self.note_parts_passed(body, call, callee, sig);
        if itself {
            if body.lambdas > 0 && !body.contract {
                self.errors.push(Error::unsupported(
                    call.pos,
                    "a call of a function from itself inside a lambda",
                ));
                return;
            }
            // A proof is never run, so what it does last costs nothing.
            if !tail_positions(own).contains(&call.pos)
                && !body.contract
                && !is_proof(own)
                && !defs.is_proof_ty(&body.gives)
            {
                self.needs_named(
                    body,
                    "Alloc",
                    call.pos,
                    "a call of itself that is not the last thing the function does",
                );
            }
        }
        if own.decreases.is_empty()
            || target.decreases.is_empty()
            || (!itself && own.decreases.len() != target.decreases.len())
            || body.lambdas > 0
            || body.contract
            || body.skip_proofs
            || matches!(body.numbers, Numbers::Finding(_))
        {
            return;
        }
        // A call with an argument for no parameter is reported, and proves nothing.
        let Some(places) = params_of(&sig.params, sig.by_position(), &call.args) else {
            return;
        };
        let mut given: Vec<Option<&Expr>> = vec![None; target.params.len()];
        for (arg, place) in call.args.iter().zip(places) {
            given[place] = Some(&arg.value);
        }
        // What a parameter is at the call is its argument, or its default when
        // the call leaves it out.
        let args: Vec<(&str, &Expr)> = (target.params.iter().zip(&given))
            .filter_map(|(p, g)| g.or(p.default.as_ref()).map(|e| (p.name.as_str(), e)))
            .collect();
        let outcome = match (
            self.measure_of(body, &own.decreases, &[]),
            self.measure_of(body, &target.decreases, &args),
        ) {
            (Some(before), Some(after)) => self.decreased_by(body, &own.decreases, &before, &after),
            _ => Err(proof::Unproven::Smaller(
                own.decreases
                    .iter()
                    .map(written_expr)
                    .collect::<Vec<_>>()
                    .join(", "),
            )),
        };
        let goal = match outcome {
            Ok(()) => return,
            Err(proof::Unproven::Smaller(m)) => format!("`{m}` is smaller at this call"),
            Err(proof::Unproven::NotBelowZero(m)) => {
                format!("`{m}` is not below zero at this call")
            }
        };
        let error = Error::new(
            call.pos,
            format!("cannot prove that {goal}, so `{}` may not end", own.name),
        )
        .with_fix(
            "check what the call needs first with an `if`, or make each call make the \
             measure smaller",
        );
        if itself {
            self.errors.push(error);
        } else if let Some(from) = defs
            .file
            .functions
            .iter()
            .position(|f| std::ptr::eq(&**f, own))
            && !self
                .cross
                .iter()
                .any(|(a, b, e)| (*a, *b) == (from, callee) && *e == error)
        {
            self.cross.push((from, callee, error));
        }
    }

    /// Notes the places at which a call passes a part of the parameter of
    /// the function it is written in at the same place, which `recursion`
    /// reads. A call checked again keeps only the places found each time.
    fn note_parts_passed(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        callee: usize,
        sig: &Signature,
    ) {
        let defs = self.defs;
        let Some(own) = body.f else { return };
        if body.lambdas > 0 || body.contract || matches!(body.numbers, Numbers::Finding(_)) {
            return;
        }
        let Some(from) = (defs.file.functions.iter()).position(|f| std::ptr::eq(&**f, own)) else {
            return;
        };
        let Some(places) = params_of(&sig.params, sig.by_position(), &call.args) else {
            return;
        };
        let mut parts = Vec::new();
        for (arg, place) in call.args.iter().zip(places) {
            if self.part_of(body, &arg.value) == Some(place) {
                parts.push(place);
            }
        }
        match self.parts_passed.get_mut(&call.pos) {
            Some((_, _, was)) => was.retain(|p| parts.contains(p)),
            None => {
                self.parts_passed.insert(call.pos, (from, callee, parts));
            }
        }
    }

    /// The place of the parameter that `e` is, or is a part of.
    pub(super) fn whole_or_part(&mut self, body: &mut Body<'a>, e: &Expr) -> Option<usize> {
        self.param_place(body, e).or_else(|| self.part_of(body, e))
    }

    /// The place of the parameter that `e` names, when it is one that never
    /// changes.
    fn param_place(&self, body: &Body<'a>, e: &Expr) -> Option<usize> {
        let Expr::Name { name, .. } = e else {
            return None;
        };
        let at = body.names.iter().rposition(|(n, _)| n == name)?;
        if at >= body.params || body.vars.contains(name) {
            return None;
        }
        body.f?.params.iter().position(|p| &p.name == name)
    }

    /// The place of the parameter that `e` is a part of, and not the whole
    /// of: a name bound to a part of it, a field of it or of a part, or a
    /// piece of it or of a part that `arith` proves shorter.
    fn part_of(&mut self, body: &mut Body<'a>, e: &Expr) -> Option<usize> {
        match e {
            Expr::Name { name, .. } => {
                let at = body.names.iter().rposition(|(n, _)| n == name)?;
                if body.vars.contains(name) {
                    return None;
                }
                (body.parts.iter())
                    .find(|(part, _)| *part == at)
                    .map(|&(_, k)| k)
            }
            Expr::Field { of, .. } => self.whole_or_part(body, of),
            Expr::Slice { of, from, to, .. } => {
                let k = self.whole_or_part(body, of)?;
                self.proves_shorter(body, of, (from.as_deref(), to.as_deref()))
                    .then_some(k)
            }
            _ => None,
        }
    }

    /// Whether the functions that call one another with `f`, by the calls
    /// noted, each pass a part of the caller's parameter at one place that
    /// all of them share, which ends as a value holds only so many parts.
    /// Each call in `calls` must be one of them.
    fn structural(&self, f: usize, calls: &[Pos]) -> bool {
        let edges: Vec<&(usize, usize, Vec<usize>)> = self.parts_passed.values().collect();
        let reach = |forward: bool| {
            let mut seen = vec![f];
            let mut k = 0;
            while k < seen.len() {
                let at = seen[k];
                for &&(a, b, _) in &edges {
                    let (from, to) = if forward { (a, b) } else { (b, a) };
                    if from == at && !seen.contains(&to) {
                        seen.push(to);
                    }
                }
                k += 1;
            }
            seen
        };
        let (ahead, behind) = (reach(true), reach(false));
        let circle: Vec<usize> = ahead.into_iter().filter(|g| behind.contains(g)).collect();
        let mut shared: Option<Vec<usize>> = None;
        for (a, b, places) in &edges {
            if circle.contains(a) && circle.contains(b) {
                let now = shared.get_or_insert_with(|| places.clone());
                now.retain(|p| places.contains(p));
            }
        }
        let noted = calls.iter().all(|pos| {
            self.parts_passed
                .get(pos)
                .is_some_and(|(a, b, _)| circle.contains(a) && circle.contains(b))
        });
        noted && shared.is_some_and(|s| !s.is_empty())
    }

    /// Checks the parts of the `decreases` of a function: each is a whole number
    /// of an unsigned type over the parameters, which is never computed when
    /// the program runs.
    pub(super) fn measure_parts(&mut self, body: &mut Body<'a>, f: &Function) {
        for e in &f.decreases {
            // It is an exact number, never computed, so what it does with a
            // number that does not fit is nothing the program asks of `arith`.
            let contract = std::mem::replace(&mut body.contract, true);
            let gives = self.expr(body, e, &Want::Any);
            body.contract = contract;
            // A number that is written is of the type the other parts are, as
            // the `2` of `decreases toks.size - at, 2` is.
            let written = matches!(
                e,
                Expr::Number {
                    negative: false,
                    ..
                }
            );
            if !written
                && !matches!(gives, Ty::Int(t) if !t.signed())
                && !matches!(gives, Ty::Unknown | Ty::Flex(_))
            {
                let given = self.defs.describe(&gives, body.scope);
                self.errors.push(Error::new(
                    e.pos(),
                    format!(
                        "`decreases` is a whole number of an unsigned type, and this is {given}"
                    ),
                ));
            }
        }
    }

    /// Checks parameters, each named once in `f`, and the types of the
    /// parameters and the result, among the type parameters of `scope`.
    pub(super) fn params(&mut self, f: &Function, scope: &Scope) {
        let prev_bounds = self.defs.bound_params.replace(
            f.params
                .iter()
                .map(|p| (p.name.clone(), p.ty.clone(), p.mutable))
                .collect(),
        );
        for (i, p) in f.params.iter().enumerate() {
            if f.params[..i].iter().any(|q| q.name == p.name) {
                self.errors.push(Error::new(
                    p.pos,
                    format!("`{}` is already defined in `{}`", p.name, f.name),
                ));
            }
            self.param_ty(&p.ty, scope);
        }
        match &f.result {
            // A function that gives a function gives the one function it names.
            Some(t) if t.function => {
                if let Some(Ty::Named(g)) = self.defs.returned_function(f, scope) {
                    self.returned_effects(t.pos, g);
                }
                let returns_code_call = matches!(
                    f.body.last(),
                    Some(Stmt::Expr(Expr::Call(c)))
                        if c.qualifier.is_none()
                            && c.through.is_none()
                            && self.defs.function(c.name_pos, &c.callee).is_some_and(|callee| {
                                code::is_code_fn(self.defs, &self.defs.signatures[callee])
                            })
                );
                if self.defs.returned_function(f, scope).is_none()
                    && self.defs.returned_parameter(f, scope).is_none()
                    && !returns_code_call
                {
                    self.errors.extend(self.which_function(f, scope, t.pos));
                }
            }
            // A struct that holds functions is the one the body builds, unless
            // its implicit type parameters are already bound by an enclosing `impl`.
            Some(t)
                if !scope.implicit_at.contains_key(&t.pos)
                    && self.defs.implicit_result(t, scope).is_some() =>
            {
                for a in &t.args {
                    self.ty(a, scope);
                }
                let u = self.defs.implicit_result(t, scope).expect("checked");
                if self.defs.returned_struct(f, t, u, scope).is_none() {
                    self.errors.extend(self.which_function(f, scope, t.pos));
                }
            }
            Some(t) => {
                self.ty(t, scope);
            }
            None => {}
        }
        self.defs.bound_params.replace(prev_bounds);
    }

    /// The error for a function whose result is a function, or holds one, that is
    /// not known from its body: a lambda that is given and reads a name that is
    /// not a parameter, whose type is not known before the body is checked, or a
    /// choice between functions. A lambda that reads a value that is lent is
    /// refused where it is written, and says so there.
    fn which_function(&self, f: &Function, scope: &Scope, at: Pos) -> Option<Error> {
        let defs = self.defs;
        let mut found = Vec::new();
        for tail in super::tails(&f.body) {
            super::walk(tail, &mut found);
        }
        let lambdas: Vec<&Lambda> = found
            .into_iter()
            .filter_map(|e| match e {
                Expr::Lambda(l) if defs.env_of(l).is_some() => Some(&**l),
                _ => None,
            })
            .collect();
        let local = lambdas.iter().find_map(|l| {
            let s = defs.env_of(l)?;
            let field = defs.file.structs[s]
                .fields
                .iter()
                .find(|field| !f.params.iter().any(|p| p.name == field.name))?;
            Some((l.pos, field.name.as_str()))
        });
        // Each lambda that is given reads a parameter whose value is lent.
        let lent = !lambdas.is_empty()
            && lambdas.iter().all(|l| {
                let s = defs.env_of(l).expect("checked");
                defs.file.structs[s].fields.iter().any(|field| {
                    (f.params.iter().find(|p| p.name == field.name)).is_some_and(|p| {
                        !ownership::copies(defs, scope, &defs.quietly(&p.ty, scope))
                    })
                })
            });
        match local {
            Some((pos, name)) => Some(Error::new(
                pos,
                format!(
                    "a lambda that is given reads only the parameters of its function, as \
                     what a function gives is known before its body is checked, and this one \
                     reads `{name}`"
                ),
            )),
            None if lent => None,
            None => Some(Error::new(at, WHICH_FUNCTION)),
        }
    }

    /// Reports the effects of function `g`, written at `value`, where it goes
    /// into a function type, which `place` says, as a function type states no
    /// effect. Whoever calls what is stored is checked against the type alone.
    pub(super) fn stored_effects(&mut self, value: &Expr, g: usize, place: &str) {
        let defs = self.defs;
        let signature = &defs.signatures[g];
        if let Some(effect) = signature.effects.first() {
            let name = written_name(&defs.file.functions[g].name);
            let shown = defs.effect_written_in(value.pos(), effect);
            self.errors.push(Error::new(
                value.pos(),
                format!(
                    "`{name}` needs the `{shown}` effect, and {place} states none, so a function that \
                     needs one is not stored there",
                ),
            ));
        }
    }

    /// Reports the effect of function `g`, which a function gives as its result,
    /// whose type states none.
    fn returned_effects(&mut self, pos: Pos, g: usize) {
        let defs = self.defs;
        if let Some(effect) = defs.signatures[g].effects.first() {
            let name = written_name(&defs.file.functions[g].name);
            let shown = defs.effect_written_in(pos, effect);
            self.errors.push(Error::new(
                pos,
                format!(
                    "`{name}` needs the `{shown}` effect, and this result type states none, so a \
                     function that needs one is not given",
                ),
            ));
        }
    }

    /// Checks the signature of function `f`: its type parameters, each
    /// named by a parameter's type, its types, and its list of effects.
    pub(super) fn signature(&mut self, f: usize) {
        let defs = self.defs;
        let def = &defs.file.functions[f];
        if defs.function_names.get_in(0, "main") != Some(f) {
            self.generics(&def.generics, &format!("`{}`", def.name), Owner::Function);
            let sig = &defs.signatures[f];
            let mut known: Vec<bool> = def
                .generics
                .iter()
                .map(|g| {
                    def.params
                        .iter()
                        .any(|p| type_names(&p.ty).iter().any(|(n, _)| *n == g.name))
                })
                .collect();
            defs.determine_by_outs(&sig.scope.requires, &mut known);
            for (g, &named) in def.generics.iter().zip(&known) {
                let std_return_param = of_std(def.pos)
                    && def
                        .result
                        .as_ref()
                        .is_some_and(|t| type_names(t).iter().any(|(n, _)| *n == g.name));
                if !named && !code::is_code_fn(defs, sig) && !std_return_param {
                    self.errors.push(Error::unsupported(
                        g.pos,
                        "a type parameter that no parameter's type names",
                    ));
                }
            }
        }
        defs.requirements(&def.needs, &defs.signatures[f].scope, &mut self.errors);
        self.params(def, &defs.signatures[f].scope);
        self.defaults(def, &defs.signatures[f]);
        self.contracts(def, &defs.signatures[f]);
        self.effects(&def.effects);
        self.parameter_effects(def);
        if code::is_code_fn(defs, &defs.signatures[f]) && !def.effects.is_empty() {
            self.errors.push(Error::new(
                def.effects[0].1,
                format!(
                    "`{}` is a function over code, which carries no effect",
                    def.name
                ),
            ));
        }
    }

    /// Checks a default: it uses no name, carries no effect, and gives
    /// `needed`, among the type parameters of `scope`. `params` are the
    /// parameters of the function it is in, if it is in one.
    pub(super) fn default(
        &mut self,
        value: &Expr,
        needed: &Ty,
        scope: &'a Scope,
        params: Vec<&'a str>,
        extra: Vec<Effect>,
        is_code_fn: bool,
    ) {
        let mut body = Body {
            f: None,
            default: Some(params),
            scope,
            listed: Vec::new(),
            extra,
            unknown_effect: false,
            missing: Vec::new(),
            missing_at: Vec::new(),
            used: Vec::new(),
            names: Vec::new(),
            params: 0,
            vars: Vec::new(),
            numbers: Numbers::Off,
            decided: HashMap::new(),
            facts: proof::Facts::default(),
            tails: Vec::new(),
            gives: Ty::Nothing,
            contract: false,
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
            skip_proofs: self.defs.skip_proofs(value.pos()),
            comptime_names: Vec::new(),
            const_ints: Vec::new(),
            comptime_known: Set::default(),
            in_code: 0,
            is_code_fn,
            owner: None,
        };
        let gives = self.expr(&mut body, value, &Want::Ty(needed.clone()));
        self.expect(&mut body, value, &gives, needed);
    }

    /// Checks the defaults of the parameters of `f`, whose signature is
    /// `sig`: the parameters with one come after those without, and each
    /// default is as `default` requires.
    pub(super) fn defaults(&mut self, f: &'a Function, sig: &'a Signature) {
        let is_code_fn = code::is_code_fn(self.defs, sig);
        let names: Vec<&str> = f.params.iter().map(|p| p.name.as_str()).collect();
        let mut first = None;
        let positional = (f.params.iter())
            .position(|p| p.by_name)
            .unwrap_or(f.params.len());
        for (i, (p, (_, ty))) in f.params.iter().zip(&sig.params).enumerate() {
            // A final parameter before `;` that takes a function may come after
            // those with defaults, as a lambda after a call is for it.
            let last_fn = i + 1 == positional && p.ty.function;
            // The parameters after `;` are given by name, in any order.
            let ordered = i < positional;
            match (&p.default, first) {
                (None, Some(_)) if last_fn => {}
                // The default of a proof is `arith`, which the parser reads and
                // which is no value.
                (Some(value), _) if p.ty.statement.is_some() => {
                    self.proof_names.insert(addr(value));
                    first = first.or(Some(p.name.as_str()));
                }
                (Some(value), _) => {
                    first = first.or(Some(p.name.as_str()));
                    let extra = sig.fn_effects.get(i).cloned().unwrap_or_default();
                    self.default(value, ty, &sig.scope, names.clone(), extra, is_code_fn);
                }
                (None, Some(q)) if ordered => self.errors.push(
                    Error::new(
                        p.pos,
                        format!(
                            "`{}` has no default, and comes after `{q}`, which has one",
                            p.name
                        ),
                    )
                    .with_fix(format!(
                        "move `{}` before `{q}`, or give it a default",
                        p.name
                    )),
                ),
                (None, _) => {}
            }
        }
    }

    /// Reports a body that ends with a statement that gives nothing, the
    /// one at `pos`, where `f` returns the type written `t`.
    pub(super) fn ends_with_nothing(&mut self, f: &Function, pos: Pos, t: &str) {
        self.errors.push(Error::new(
            pos,
            format!(
                "`{}` returns `{t}`, and its body ends with a binding or an assignment, \
                 which gives nothing",
                f.name
            ),
        ));
    }

    /// Checks a `return`: what it gives is the result of the function or the
    /// lambda around it, and a `return` with no value is where that gives
    /// nothing.
    pub(super) fn returning(&mut self, body: &mut Body<'a>, value: Option<&Expr>, pos: Pos) {
        let defs = self.defs;
        let needed = body.returns.clone();
        match value {
            None => {
                if needed != Ty::Nothing && !needed.unknown() {
                    let needed = defs.describe(&needed, body.scope);
                    self.errors.push(
                        Error::new(
                            pos,
                            format!("this `return` has no value, where {needed} is needed"),
                        )
                        .with_fix("write the value after `return`"),
                    );
                }
            }
            Some(value) => {
                let want = match &needed {
                    Ty::Nothing => Want::Unused,
                    t if t.unknown() => Want::Any,
                    t => Want::Ty(t.clone()),
                };
                let tails_before = body.tails.len();
                if body.lambdas == 0 && body.f.is_some_and(|f| !f.ensures.is_empty()) {
                    proof::expr_tails(value, &mut body.tails);
                }
                let gives = self.expr(body, value, &want);
                match (&needed, &body.returned) {
                    (Ty::Nothing, _) => {
                        if !matches!(gives, Ty::Nothing | Ty::Unknown) {
                            let given = defs.describe(&gives, body.scope);
                            self.errors.push(Error::new(
                                value.pos(),
                                format!("this `return` gives {given}, where nothing is needed"),
                            ));
                        }
                    }
                    (t, Some(first)) if t.unknown() => {
                        let first = first.clone();
                        self.expect(body, value, &gives, &first);
                    }
                    (t, None) if t.unknown() => body.returned = Some(gives),
                    (t, _) => self.expect(body, value, &gives, t),
                }
                body.tails.truncate(tails_before);
            }
        }
    }

    /// Settles the types of lambda `l` among those `wanted` of it, the
    /// result last, which are unknown where what it is passed to leaves them
    /// open: a type it writes takes the place of one that is open, and one
    /// that is not the type wanted is an error at the type.
    pub(super) fn written_types(&mut self, body: &mut Body<'a>, l: &Lambda, wanted: &mut [Ty]) {
        let defs = self.defs;
        let written = l.types.iter().chain(std::iter::once(&l.result));
        for (slot, t) in wanted.iter_mut().zip(written) {
            let Some(t) = t else { continue };
            let ty = self.ty_in_body(body, t);
            if ty == Ty::Unknown {
                continue;
            }
            if agrees(slot, &ty) {
                *slot = ty;
            } else {
                self.errors.push(Error::new(
                    t.pos,
                    format!(
                        "this is {}, where the function type needs {}",
                        defs.describe(&ty, body.scope),
                        defs.describe(slot, body.scope)
                    ),
                ));
            }
        }
    }

    /// Binds a name to a lambda that reads names of its function, which is
    /// called in the same body.
    pub(super) fn bind_env<'e>(
        &mut self,
        body: &mut Body<'a>,
        name: &str,
        pos: Pos,
        l: &'e Lambda,
    ) -> End<'e> {
        let held = self.held_lambda(body, l, "bound to a name", false);
        if body.names.iter().any(|(n, _)| n == name) {
            self.errors.push(self.defined_twice(body, name, pos));
        } else {
            body.names.push((name.to_string(), held));
        }
        End::Binding(pos)
    }

    /// Checks a lambda that reads names of its function, where it is bound to a
    /// name, stored in a field, or returned, which `place` says. Its body is
    /// checked where it is written, and it has the type of the struct that holds
    /// what it reads, at the types those names have. A lambda that is `kept`,
    /// stored or returned, carries no effect, as the type that holds it states
    /// none.
    pub(super) fn held_lambda(
        &mut self,
        body: &mut Body<'a>,
        l: &Lambda,
        place: &str,
        kept: bool,
    ) -> Ty {
        let defs = self.defs;
        let s = defs.env_of(l).expect("a struct for the lambda");
        let fields = &defs.file.structs[s].fields;
        let own = defs.file.structs[s].generics.len() - fields.len();
        let mut args: Vec<Ty> = (0..own).map(Ty::Param).collect();
        let mut lent = false;
        for field in fields {
            let ty = match body.names.iter().rfind(|(n, _)| *n == field.name) {
                Some((_, ty)) => ty.clone(),
                None => Ty::Unknown,
            };
            // A lambda that is kept takes the values it reads, which the ownership
            // check gives away. One that a `mut` holds could change or move after a
            // lambda that is bound reads it, so it is refused as one that is lent.
            if !ty.unknown()
                && !ownership::copies(defs, body.scope, &ty)
                && !kept
                && body.vars.contains(&field.name)
            {
                lent = true;
            }
            args.push(ty);
        }
        if lent {
            self.errors.push(Error::new(
                l.pos,
                format!("a lambda cannot be {place}, as it is only passed to a call"),
            ));
        }
        if !args[own..].iter().any(Ty::unknown) {
            self.probed.insert(s, args[own..].to_vec());
        }
        let inferred = leaves_a_type_out(l);
        // A lambda that leaves types out has the types the calls of it gave, as
        // the look before found them.
        let wanted = match defs.env_lambda(s) {
            Some((_, items)) if inferred => {
                let mut items = items.clone();
                // What the body gives is the result, whatever the look before
                // found it was.
                if l.result.is_none() {
                    *items.last_mut().expect("a result") = Ty::Unknown;
                }
                items
            }
            _ => vec![Ty::Unknown; l.params.len() + 1],
        };
        let mut refused = false;
        if inferred && defs.env_unsettled.contains(&s) {
            refused = true;
            self.errors.push(Error::new(
                l.pos,
                "the parameters of this lambda are inferred from calls that pass what other calls of it give, so each look at them is wider than the one before, and they are written, as `fn(v: f32) -> f32 { ... }`",
            ));
        } else if inferred
            && !self.probing
            && (wanted[..l.params.len()].iter().any(Ty::unknown)
                || defs.env_calls.get(&s).is_none_or(Vec::is_empty))
        {
            refused = true;
            self.errors.push(Error::new(
                l.pos,
                "a lambda bound to a name writes the type of each parameter and of its result, as `fn(v: f32) -> f32 { ... }`, unless a call of it in the same body gives them",
            ));
        }
        self.from_calls = defs.env_calls.get(&s).cloned().filter(|_| inferred);
        let listed = kept.then(|| std::mem::take(&mut body.listed));
        body.kept += usize::from(kept);
        let checked = self.lambda(body, l, &wanted, false);
        body.kept -= usize::from(kept);
        if inferred {
            self.gave
                .insert(s, std::mem::replace(&mut self.lambda_gave, Ty::Unknown));
        }
        if let Some(listed) = listed {
            body.listed = listed;
        }
        match checked {
            _ if refused => Ty::Unknown,
            Ty::Fn(_) if !lent => Ty::Struct(s, args),
            // What the calls of it pass is not known yet, so it has no type.
            _ if inferred && !lent => Ty::Struct(s, args),
            _ => Ty::Unknown,
        }
    }

    /// Checks a lambda passed where a function is needed whose parameters
    /// and result, the result last, are of the types `wanted`, which may be
    /// partly known, and gives its type. Its body is checked where it is
    /// written, against the effects of the function it is written in, and
    /// it may assign that function's `mut`s.
    pub(super) fn lambda(
        &mut self,
        body: &mut Body<'a>,
        l: &Lambda,
        wanted: &[Ty],
        quiet: bool,
    ) -> Ty {
        let defs = self.defs;
        let params = wanted.len() - 1;
        let mut wanted = wanted.to_vec();
        if l.params.len() == params {
            self.written_types(body, l, &mut wanted);
        }
        let wanted = &wanted[..];
        let (result, params) = wanted.split_last().expect("a result");
        if l.params.len() != params.len() {
            let needed = Ty::Fn(wanted.to_vec());
            self.errors.push(Error::new(
                l.pos,
                format!(
                    "this lambda takes {}, where {} is needed, which takes {}",
                    count(l.params.len(), "parameter"),
                    defs.describe(&needed, body.scope),
                    params.len()
                ),
            ));
            return Ty::Unknown;
        }
        let outer = body.names.len();
        let vars = body.vars.len();
        let known = body.facts.mark();
        let assigned = self.assigned_vars(body, &[&l.body]);
        self.forget_all(body);
        let loops = body.loops;
        body.outer_loops += std::mem::take(&mut body.loops);
        let mut types = Vec::new();
        let from_calls = self.from_calls.take();
        for (i, ((name, pos), ty)) in l.params.iter().zip(params).enumerate() {
            let twice = l.params[..i].iter().any(|(n, _)| n == name)
                || body.names.iter().any(|(n, _)| n == name);
            if twice {
                self.errors.push(self.defined_twice(body, name, *pos));
            }
            types.push(ty.clone());
            // The ownership check reads the type of a parameter from here.
            self.types.insert(addr(&l.params[i]), ty.clone());
            if let Some(calls) = &from_calls
                && l.types[i].is_none()
            {
                self.lambda_from.insert(body.names.len(), calls.clone());
            }
            body.names.push((name.clone(), ty.clone()));
            // A parameter the lambda changes for its caller is assigned as a
            // `mut` is.
            if l.mutable.get(i) == Some(&true) {
                body.vars.push(name.clone());
                if let Ty::Int(t) = &ty {
                    body.facts.track_fresh_int(body.names.len() - 1, *t);
                }
            }
        }
        // A block whose type is not settled by the call it is passed to is
        // checked once to find what it gives, and again with that settled, so
        // that a `try` in it knows what the block leaves with.
        let (names_in, vars_in) = (body.names.len(), body.vars.len());
        let mut settled = result.clone();
        // Only a block with a `try` in it needs the second look, and one that
        // is looked at to find what it gives is not looked at twice inside.
        let has_try = exprs(values(&l.body))
            .into_iter()
            .any(|e| matches!(e, Expr::Match(m) if matches!(m.form, Form::Try)));
        let mut again = !quiet && has_try && !self.discovering && settled.unknown();
        // A block that was looked at already, to find what it gives, is not
        // looked at again for that.
        if again && let Some(found) = self.found.get(&addr(l)) {
            settled = found.clone();
            again = false;
        }
        let (end, returned) = loop {
            let want = match &settled {
                Ty::Nothing => Want::Unused,
                Ty::Unknown if quiet => Want::Ty(Ty::Unknown),
                // An enum whose type arguments are partly known is wanted as
                // it is, so that `.ok(())` finds the error type the signature
                // gives.
                t @ Ty::Enum(..) if t.unknown() => Want::Ty(t.clone()),
                t if t.unknown() => Want::Any,
                t => Want::Ty(t.clone()),
            };
            // What the first look at the block leaves with has a hole where
            // the call has not said, which is filled so that a `try` in the
            // block still gives what it holds.
            let returns = if again || (self.discovering && has_try) {
                filled(&settled)
            } else {
                settled.clone()
            };
            let outer_returns = std::mem::replace(&mut body.returns, returns);
            let outer_returned = body.returned.take();
            body.lambdas += 1;
            let before = self.errors.len();
            let outer_discovering = self.discovering;
            self.discovering = outer_discovering || again;
            let end = self.block(body, &l.body, &want);
            // A `try` in a block that the call does not give a type is refused
            // for what the block gives, which is the type it leaves with.
            if result.unknown() && !settled.unknown() {
                let gives = defs.text(&settled, body.scope);
                for error in &mut self.errors[before..] {
                    if error
                        .message
                        .starts_with("there is no implementation of `Try` for")
                    {
                        error.message = format!(
                            "this block gives `{gives}`, which `try` cannot return a failure from"
                        );
                    }
                }
            }
            self.discovering = outer_discovering;
            body.lambdas -= 1;
            body.returns = outer_returns;
            let returned = std::mem::replace(&mut body.returned, outer_returned);
            if again
                && let End::Value(gives, _) = &end
                && !gives.unknown()
            {
                again = false;
                self.errors.truncate(before);
                body.truncate_names(names_in);
                body.vars.truncate(vars_in);
                body.facts.reset(&known);
                settled = gives.clone();
                continue;
            }
            if self.discovering
                && has_try
                && settled.unknown()
                && let End::Value(gives, _) = &end
                && !gives.unknown()
            {
                self.found.insert(addr(l), gives.clone());
            }
            break (end, returned);
        };
        let result = match returned {
            Some(t) if settled.unknown() => &t.clone(),
            _ => &settled,
        };
        let mut gives = match (end, result) {
            _ if proof::ends_in_exit(&l.body) => result.clone(),
            (End::Value(gives, value), Ty::Nothing) => {
                if !matches!(gives, Ty::Nothing | Ty::Unknown) {
                    self.expect(body, value, &gives, result);
                }
                Ty::Nothing
            }
            (_, Ty::Nothing) => Ty::Nothing,
            (End::Value(gives, value), result) if !result.unknown() => {
                self.expect(body, value, &gives, result);
                result.clone()
            }
            (End::Value(gives, _), _) => gives,
            (End::Empty, result) if !result.unknown() => {
                let needed = defs.describe(result, body.scope);
                self.errors.push(Error::new(
                    l.end,
                    format!(
                        "this lambda's body is empty, which gives nothing, where {needed} is needed"
                    ),
                ));
                Ty::Unknown
            }
            (End::Binding(pos), result) if !result.unknown() => {
                let needed = defs.describe(result, body.scope);
                self.errors.push(Error::new(
                    pos,
                    format!(
                        "this lambda ends with a binding or an assignment, which gives nothing, \
                         where {needed} is needed"
                    ),
                ));
                Ty::Unknown
            }
            (End::Empty | End::Binding(_), _) => Ty::Nothing,
        };
        if !gives.unknown() && self.check_dyn_dims_escape(body, outer, &gives, l.end) {
            gives = Ty::Unknown;
        }
        body.truncate_names(outer);
        self.lambda_from.retain(|at, _| *at < outer);
        body.vars.truncate(vars);
        body.facts.reset(&known);
        self.forget(body, &assigned);
        body.outer_loops -= loops;
        body.loops = loops;
        self.lambda_gave = gives.clone();
        types.push(gives);
        Ty::func(types)
    }

    /// Checks the name of function `f`, at `pos`, passed as a value, and
    /// gives its type. A function type states no effect, so the effects of
    /// `f` are required of the function the name is written in, as those
    /// of a lambda that calls it are.
    pub(super) fn function_value(
        &mut self,
        body: &mut Body<'a>,
        expr: &Expr,
        f: usize,
        pos: Pos,
    ) -> Ty {
        let defs = self.defs;
        let sig = &defs.signatures[f];
        let name = &defs.file.functions[f].name;
        let error = if code::is_code_fn(defs, sig) && !body.is_code_fn {
            let short = name.split('@').next().unwrap_or(name);
            Error::new(
                pos,
                format!(
                    "`{short}` is a function over code checked at compile time and must be called directly, not passed as a function value"
                ),
            )
            .with_fix(format!("call `{short}(...)` directly"))
        } else if !sig.scope.names.is_empty() && !name.starts_with("lambda@") {
            Error::unsupported(pos, "passing a function with type parameters as a value")
        } else if sig.params.iter().any(|(_, t)| t.holds_fn()) {
            Error::unsupported(pos, "passing a function that takes a function as a value")
        } else if !defs.file.functions[f].requires.is_empty() {
            Error::new(
                pos,
                format!(
                    "`{name}` has a `requires`, which a function type does not state, so it is \
                     only called by its name"
                ),
            )
        } else {
            for effect in &sig.effects {
                self.needs(body, effect, pos, &format!("`{name}`"));
            }
            self.fn_values.insert(addr(expr), f);
            let mut items: Vec<Ty> = sig.params.iter().map(|(_, t)| t.clone()).collect();
            items.push(sig.gives.clone());
            if items.contains(&Ty::Unknown) {
                // A type the file does not name, as the `Stream` of `print`,
                // would pass for any type, and lower to no value.
                self.errors.push(Error::unsupported(
                    pos,
                    "passing a function with a type this file does not name as a value",
                ));
                return Ty::Unknown;
            }
            return Ty::func(items);
        };
        self.errors.push(error);
        Ty::Unknown
    }

    /// Checks a call of a name that holds a function whose parameters and
    /// result, the result last, are of the types `items`. Its arguments are
    /// given by position, and it carries no effect.
    pub(super) fn value_call(&mut self, body: &mut Body<'a>, call: &Call, items: &[Ty]) -> Ty {
        self.value_calls.insert(addr(call));
        let (gives, params) = items.split_last().expect("a result");
        let name = &call.callee;
        let mut given = vec![false; params.len()];
        let mut passed = vec![Ty::Unknown; params.len()];
        let free = std::mem::take(&mut self.free_args);
        let mut next = 0;
        for arg in &call.args {
            let at = if arg.after {
                params.len().checked_sub(1)
            } else {
                next += 1;
                Some(next - 1).filter(|i| *i < params.len())
            };
            let error = if let Some((_, pos)) = &arg.name {
                Some(Error::new(
                    *pos,
                    format!(
                        "the arguments of `{name}` are given by position, as it is a function a name holds"
                    ),
                ))
            } else {
                match at {
                    Some(i) if given[i] => Some(Error::new(
                        arg.value.pos(),
                        format!("the argument for the last parameter of `{name}` is given twice"),
                    )),
                    Some(i) if arg.after && !matches!(params[i], Ty::Fn(_) | Ty::Unknown) => {
                        Some(Error::new(
                            arg.value.pos(),
                            format!(
                                "a lambda after a call is for its last parameter, and that of \
                                 `{name}` takes no function"
                            ),
                        ))
                    }
                    Some(_) => None,
                    None => Some(Error::new(
                        arg.value.pos(),
                        format!(
                            "`{name}` takes {}, and this is one more",
                            count(params.len(), "argument")
                        ),
                    )),
                }
            };
            if let Some(error) = error {
                self.errors.push(error);
                self.expr(body, &arg.value, &Want::Ty(Ty::Unknown));
                continue;
            }
            let i = at.expect("a parameter");
            given[i] = true;
            // What a call passes where nothing says the type is the smallest range
            // that holds it, so that a number written out is its own range.
            let free = free && params[i].unknown();
            let want = if free {
                Want::Any
            } else {
                Want::Ty(params[i].clone())
            };
            let mut value = self.expr(body, &arg.value, &want);
            if free
                && let Ty::Int(_) = value
                && !matches!(arg.value, Expr::Name { .. })
                && let Some((low, high)) = self.known_range(body, &arg.value)
                && let Some(exact) = Int::between(low, high)
            {
                value = Ty::Int(exact);
            }
            self.expect(body, &arg.value, &value, &params[i]);
            passed[i] = value;
        }
        self.last_args = passed;
        let missing = given.iter().filter(|g| !**g).count();
        if missing > 0 {
            self.errors.push(Error::new(
                call.end,
                format!(
                    "`{name}` takes {}, and this call gives {}",
                    count(params.len(), "argument"),
                    params.len() - missing
                ),
            ));
        }
        gives.clone()
    }

    /// Reports a type given for a type parameter that holds a function,
    /// and gives whether there is one.
    pub(super) fn function_for_parameter(&mut self, sol: &[Option<Ty>], pos: Pos) -> bool {
        if sol.iter().flatten().any(Ty::holds_fn) {
            self.errors.push(Error::unsupported(
                pos,
                "a function given for a type parameter",
            ));
            return true;
        }
        false
    }

    /// Checks the arguments of a call that names nothing there is, for the
    /// mistakes in them.
    pub(super) fn unknown_call(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        for arg in &call.args {
            self.expr(body, &arg.value, &Want::Ty(Ty::Unknown));
        }
        Ty::Unknown
    }

    /// The type of a call of a function that gives its parameter `i`, which is a
    /// function: the type whose one value is the function or closure the argument is.
    fn argument_function(
        &mut self,
        body: &Body<'a>,
        call: &Call,
        sig: &Signature,
        sol: &[Option<Ty>],
        i: usize,
    ) -> Ty {
        match self.argument_named(body, call, sig, sol, i) {
            (Ok(named), _) => named,
            (Err(Some(msg)), value) => {
                self.errors.push(Error::new(value.pos(), msg));
                Ty::Unknown
            }
            (Err(None), _) => Ty::Unknown,
        }
    }

    /// The concrete function or closure type that the argument for parameter `i`
    /// is, when it is known at compile time, and the argument expression.
    fn argument_named<'c>(
        &mut self,
        body: &Body<'a>,
        call: &'c Call,
        sig: &Signature,
        sol: &[Option<Ty>],
        i: usize,
    ) -> (Result<Ty, Option<&'static str>>, &'c Expr) {
        let defs = self.defs;
        let places = params_of(&sig.params, sig.by_position(), &call.args).unwrap_or_default();
        let a = places.iter().position(|&p| p == i).unwrap_or(0);
        let value = &call.args[a].value;
        let known = match value {
            _ if self.fn_values.contains_key(&addr(value)) => {
                Ok(Ty::Named(self.fn_values[&addr(value)]))
            }
            Expr::Lambda(l) => match defs.env_of(l) {
                Some(s) => {
                    let fields = &defs.file.structs[s].fields;
                    let own = defs.file.structs[s].generics.len() - fields.len();
                    let mut args: Vec<Ty> = (0..own).map(Ty::Param).collect();
                    for field in fields {
                        let ty = match body.names.iter().rfind(|(n, _)| *n == field.name) {
                            Some((_, ty)) => ty.clone(),
                            None => Ty::Unknown,
                        };
                        args.push(ty);
                    }
                    if !args[own..].iter().any(Ty::unknown) {
                        self.probed.insert(s, args[own..].to_vec());
                    }
                    let items = match sig.params[i].1.solved(sol) {
                        Ty::Fn(items) if !items.iter().any(Ty::unknown) => Some(items),
                        _ => match self.types.get(&addr(value)) {
                            Some(Ty::Fn(items)) if !items.iter().any(Ty::unknown) => {
                                Some(items.clone())
                            }
                            _ => None,
                        },
                    };
                    if let Some(items) = items {
                        defs.call_env_items.borrow_mut().insert(s, items);
                    }
                    let ty = Ty::Struct(s, args);
                    self.types.insert(addr(value), ty.clone());
                    Ok(ty)
                }
                None => Err(Some(
                    "a lambda cannot be stored or returned, as it holds something lent",
                )),
            },
            Expr::Name { name, .. } => match body.names.iter().rfind(|(n, _)| n == name) {
                Some((_, t @ Ty::Named(_))) => Ok(t.clone()),
                Some((_, t @ Ty::Struct(e, _))) if defs.env_lambda(*e).is_some() => Ok(t.clone()),
                Some((_, t @ Ty::Fn(_)))
                    if body.f.is_some_and(|f| {
                        f.params.iter().any(|p| p.name == *name && p.ty.function)
                    }) =>
                {
                    Ok(t.clone())
                }
                _ => Err(Some(WHICH_FUNCTION)),
            },
            _ => match self.types.get(&addr(value)) {
                Some(t @ Ty::Named(_)) => Ok(t.clone()),
                Some(t @ Ty::Struct(e, _)) if defs.env_lambda(*e).is_some() => Ok(t.clone()),
                _ => Err(Some(WHICH_FUNCTION)),
            },
        };
        (known, value)
    }

    /// What the field a call is written on holds, when the call is
    /// `name.field(...)` and the type of `name` is a struct whose field holds a
    /// function: the function, once it is known, and otherwise the type of the
    /// function the field is written with. Gives with it the type of `name`.
    fn function_in_field(&self, body: &Body<'a>, call: &Call) -> Option<(Held, Ty)> {
        let (q, _) = call.qualifier.as_ref()?;
        let (_, receiver) = body.names.iter().rfind(|(n, _)| n == q)?;
        Some((self.held_in(receiver, &call.callee)?, receiver.clone()))
    }

    /// What the field `name` of a value of type `receiver` holds, when it
    /// holds a function.
    fn held_in(&self, receiver: &Ty, name: &str) -> Option<Held> {
        let Ty::Struct(s, args) = receiver else {
            return None;
        };
        let defs = self.defs;
        let i = defs.file.structs[*s]
            .fields
            .iter()
            .position(|f| f.name == name)?;
        Some(match defs.fields[*s][i].subst(args) {
            Ty::Named(g) => Held::Named(g),
            // A lambda that reads names is of the type of its own parameters.
            Ty::Struct(e, held) if defs.env_lambda(e).is_some() => {
                Held::Items(defs.env_items(e, &held).expect("checked"))
            }
            _ => Held::Items(
                defs.field_items[*s][i]
                    .as_ref()?
                    .iter()
                    .map(|t| t.subst(args))
                    .collect(),
            ),
        })
    }

    /// The type of field `name` on a struct of type `receiver`, if any.
    fn field_type_in(&self, receiver: &Ty, name: &str) -> Option<Ty> {
        let Ty::Struct(s, args) = receiver else {
            return None;
        };
        let defs = self.defs;
        let i = defs.file.structs[*s]
            .fields
            .iter()
            .position(|f| f.name == name)?;
        Some(defs.fields[*s][i].subst(args))
    }

    /// Checks `value(args...)` where `value` is not a function, desugaring
    /// statically to `Call.call(value, arg)`.
    fn call_trait(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        receiver_ty: Ty,
        receiver_pos: Pos,
    ) -> Ty {
        if receiver_ty.unknown() {
            return self.unknown_call(body, call);
        }
        for arg in &call.args {
            if let Some((_, pos)) = &arg.name {
                self.errors.push(Error::new(
                    *pos,
                    "calling a `Call` value takes positional arguments, not named ones",
                ));
                return self.unknown_call(body, call);
            }
        }
        let defs = self.defs;
        let k = defs.call;
        // A literal is of the argument type of the one `impl` (or bound) the callable has.
        let mut arg_types = defs.impls_of[k]
            .iter()
            .filter_map(|&n| defs.impls[n].as_ref())
            .filter_map(|info| {
                let mut sol = vec![None; info.scope.names.len()];
                if !unify(&info.args[0], &receiver_ty, &mut sol) {
                    return None;
                }
                let sol: Vec<Ty> = sol.into_iter().map(|t| t.unwrap_or(Ty::Unknown)).collect();
                Some(info.args[1].subst(&sol))
            });
        let unique_arg_ty = match (arg_types.next(), arg_types.next()) {
            (Some(one), None) if !one.unknown() => Some(one),
            _ => None,
        }
        .or_else(|| {
            let mut from_bounds = body.scope.requires.iter().filter_map(|r| {
                if r.of == k && r.types.len() >= 2 && agrees(&r.types[0], &receiver_ty) {
                    Some(r.types[1].clone())
                } else {
                    None
                }
            });
            match (from_bounds.next(), from_bounds.next()) {
                (Some(one), None) if !one.unknown() => Some(one),
                _ => None,
            }
        });
        let arg_ty = match call.args.as_slice() {
            [] => Ty::Nothing,
            [one] => {
                let want = match &unique_arg_ty {
                    Some(t) => Want::Ty(t.clone()),
                    None => Want::Any,
                };
                let t = self.expr(body, &one.value, &want);
                if t.unknown() {
                    return Ty::Unknown;
                }
                t
            }
            many => {
                let item_wants: Option<&[Ty]> = match &unique_arg_ty {
                    Some(Ty::Tuple(items)) if items.len() == many.len() => Some(items.as_slice()),
                    _ => None,
                };
                let mut items = Vec::with_capacity(many.len());
                let mut any_unknown = false;
                for (i, arg) in many.iter().enumerate() {
                    let want = match item_wants {
                        Some(ws) => Want::Ty(ws[i].clone()),
                        None => Want::Any,
                    };
                    let t = self.expr(body, &arg.value, &want);
                    if t.unknown() {
                        any_unknown = true;
                    }
                    items.push(t);
                }
                if any_unknown {
                    return Ty::Unknown;
                }
                Ty::Tuple(items)
            }
        };
        let types = vec![receiver_ty.clone(), arg_ty.clone(), Ty::Unknown];
        match defs.find(k, &types, body.scope, &mut Vec::new()) {
            Found::Yes(all, by) => {
                if call.args.len() == 1
                    && let (Ty::Int(_), Ty::Int(wide)) = (&arg_ty, &all[1])
                    && arg_ty != all[1]
                {
                    self.widened.insert(addr(&call.args[0].value), *wide);
                } else if call.args.len() >= 2
                    && let (Ty::Tuple(from_items), Ty::Tuple(to_items)) = (&arg_ty, &all[1])
                {
                    for ((arg, from), to) in call.args.iter().zip(from_items).zip(to_items) {
                        if let (Ty::Int(_), Ty::Int(wide)) = (from, to)
                            && from != to
                        {
                            self.widened.insert(addr(&arg.value), *wide);
                        }
                    }
                }
                if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                    match by {
                        traits::By::Impl(i, args) => {
                            self.resolved_calls.insert(
                                addr(call),
                                ResolvedCall::Direct(Template::Impl(i, 0), args),
                            );
                        }
                        traits::By::Bound => {
                            self.resolved_calls.insert(
                                addr(call),
                                ResolvedCall::BoundTrait(k, 0, types.clone(), Vec::new()),
                            );
                        }
                        traits::By::Given => {}
                    }
                }
                self.call_trait_calls.insert(addr(call), receiver_ty);
                all[2].clone()
            }
            Found::No => {
                let because = defs.unmet_impl_bound(k, &types, body.scope);
                self.errors.push(Error::new(
                    receiver_pos,
                    format!(
                        "there is no implementation of `Call` for {}{because}",
                        defs.types_of(k, &types, body.scope)
                    ),
                ));
                Ty::Unknown
            }
            Found::Two(a, b) => {
                self.errors.push(defs.ambiguous(call.pos, a, b));
                Ty::Unknown
            }
            Found::Unknown => Ty::Unknown,
        }
    }

    pub(super) fn call(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        let defs = self.defs;
        if self.passed_mut(body, call) {
            return self.unknown_call(body, call);
        }
        let name = call.callee.as_str();
        if let Some(base) = call.base() {
            let is_struct_target = call.through.is_none()
                && ((call.qualifier.is_none()
                    && !body.names.iter().any(|(n, _)| n == name)
                    && (defs.struct_with_args_at(call.name_pos, name).is_some()
                        || body
                            .scope
                            .aliases
                            .iter()
                            .any(|(n, ty)| n == name && matches!(ty, Ty::Struct(..)))
                        || crate::values::template(name, call.name_pos).is_some()))
                    || call.qualifier.as_ref().is_some_and(|(q, _)| {
                        crate::values::template_qualified(q, name, call.name_pos).is_some()
                    }));
            if !is_struct_target {
                self.errors.push(Error::new(
                    base.spread.expect("spread"),
                    "a struct update (`..`) can only be used when building a struct",
                ));
                return self.unknown_call(body, call);
            }
        }
        // `code { ... }` quotation expression.
        if code::is_code_expr(call)
            && defs.function(call.name_pos, "code").is_none()
            && !body.names.iter().any(|(n, _)| n == "code")
        {
            if !body.is_code_fn && body.in_code == 0 {
                self.errors.push(Error::new(
                    call.pos,
                    "`code { ... }` can only be used inside a function over code",
                ));
                return Ty::Unknown;
            }
            let Expr::Lambda(l) = &call.args[0].value else {
                unreachable!("is_code_expr");
            };
            let inner_want = match want {
                Want::Ty(t) => code::code_inner(defs, t)
                    .map(|inner| Want::Ty(inner.clone()))
                    .unwrap_or(Want::Any),
                _ => Want::Any,
            };
            body.in_code += 1;
            let mark = body.names.len();
            let mut inner_ty = match self.block(body, &l.body, &inner_want) {
                End::Value(ty, _) => ty,
                End::Empty | End::Binding(_) => Ty::Nothing,
            };
            if !inner_ty.unknown() && self.check_dyn_dims_escape(body, mark, &inner_ty, call.pos) {
                inner_ty = Ty::Unknown;
            }
            body.truncate_names(mark);
            body.in_code -= 1;
            return Ty::Enum(defs.code, vec![inner_ty]);
        }
        // `run(c)` splice inside `code { ... }`.
        if body.in_code > 0 && code::is_run_expr(call) {
            if call.args.len() != 1 || call.args[0].name.is_some() {
                self.errors.push(Error::new(
                    call.pos,
                    "`run` takes one `Code[...]` expression",
                ));
                return Ty::Unknown;
            }
            let saved_in_code = body.in_code;
            body.in_code = 0;
            let arg_ty = self.expr(body, &call.args[0].value, &Want::Any);
            body.in_code = saved_in_code;
            if arg_ty.unknown() {
                return Ty::Unknown;
            }
            if let Some(inner) = code::code_inner(defs, &arg_ty) {
                return inner.clone();
            }
            self.errors.push(Error::new(
                call.args[0].value.pos(),
                format!(
                    "`run` needs a `Code[...]` value, and this gives {}",
                    defs.describe(&arg_ty, body.scope)
                ),
            ));
            return Ty::Unknown;
        }
        // Compile-time core-term inspection & construction intrinsics inside functions over code.
        if body.is_code_fn
            && body.in_code == 0
            && call.qualifier.is_none()
            && call.through.is_none()
            && let Some(ty) = code::check_intrinsic(self, body, call, want)
        {
            return ty;
        }
        // A field that holds a function with a name is called as that function.
        // The call that gives the function, as in `chosen()(x)`.
        let through = match call.through.as_deref() {
            Some(Expr::Field { .. }) | None => None,
            Some(inner) => match self.expr(body, inner, &Want::Any) {
                Ty::Named(g) => Some(g),
                Ty::Unknown => return self.unknown_call(body, call),
                Ty::Struct(e, held) if defs.env_lambda(e).is_some() => {
                    let items = defs.env_items(e, &held).expect("checked");
                    let given = self.value_call(body, call, &items);
                    self.value_calls.remove(&addr(call));
                    return given;
                }
                Ty::Fn(items) => {
                    let given = self.value_call(body, call, &items);
                    self.value_calls.remove(&addr(call));
                    return given;
                }
                other => {
                    return self.call_trait(body, call, other, inner.pos());
                }
            },
        };
        // Calling a local proof-function binding, as `ordered(i, j, p)`.
        if call.qualifier.is_none()
            && call.through.is_none()
            && let Some(fn_prop) = body.lookup_prop(name)
            && matches!(fn_prop, statements::Prop::Fn { .. })
        {
            if let Some(res) = self.check_prop_call(body, call, &fn_prop) {
                return self.prop_ty(&res);
            }
            return Ty::Proof;
        }
        // Calling a top-level compound proof function.
        if call.qualifier.is_none()
            && call.through.is_none()
            && let Some(f) = defs.function(call.name_pos, name)
            && defs.is_compound_proof_fn(f)
        {
            if let Some(res) = self.check_top_proof_call(body, call, f) {
                return self.prop_ty(&res);
            }
            return Ty::Proof;
        }
        // Calling a proof-function field of a local struct, as `s.ordered(i, j, p)`.
        if call.through.is_none()
            && let Some((q, qpos)) = &call.qualifier
            && let Some((_, Ty::Struct(s, type_args))) =
                body.names.iter().rev().find(|(n, _)| n == q)
        {
            let s = *s;
            let sol: Vec<Option<Ty>> = type_args.iter().cloned().map(Some).collect();
            let def = &defs.file.structs[s];
            if let Some(fi) = def.fields.iter().position(|f| f.name == call.callee)
                && let Some(raw) = defs.prop_of(&def.fields[fi].ty, &defs.struct_scopes[s], &[])
                && matches!(raw, statements::Prop::Fn { .. })
            {
                let receiver_expr = Expr::Name {
                    name: q.clone(),
                    pos: *qpos,
                };
                let mut map = HashMap::new();
                for f in &def.fields {
                    map.insert(
                        f.name.clone(),
                        Expr::Field {
                            of: Box::new(receiver_expr.clone()),
                            name: f.name.clone(),
                            pos: call.name_pos,
                        },
                    );
                }
                let fn_prop = statements::subst_prop(&raw, &map);
                if let Some(res) =
                    self.check_prop_call_in_scope(body, call, &fn_prop, &defs.struct_scopes[s], sol)
                {
                    return self.prop_ty(&res);
                }
                return Ty::Proof;
            }
        }
        // The field of a name or of what an expression gives, as in
        // `sale.discount(x)` and `shop.pricing.discount(x)`.
        let field = match call.through.as_deref() {
            Some(through_expr @ Expr::Field { of, .. }) => match self.expr(body, of, &Want::Any) {
                Ty::Unknown => return self.unknown_call(body, call),
                receiver => {
                    if let Ty::Struct(s, type_args) = &receiver {
                        let def = &defs.file.structs[*s];
                        if let Some(fi) = def.fields.iter().position(|f| f.name == call.callee)
                            && let Some(raw) =
                                defs.prop_of(&def.fields[fi].ty, &defs.struct_scopes[*s], &[])
                            && matches!(raw, statements::Prop::Fn { .. })
                        {
                            let mut map = HashMap::new();
                            for f in &def.fields {
                                map.insert(
                                    f.name.clone(),
                                    Expr::Field {
                                        of: of.clone(),
                                        name: f.name.clone(),
                                        pos: call.name_pos,
                                    },
                                );
                            }
                            let fn_prop = statements::subst_prop(&raw, &map);
                            let sol = type_args.iter().cloned().map(Some).collect();
                            if let Some(res) = self.check_prop_call_in_scope(
                                body,
                                call,
                                &fn_prop,
                                &defs.struct_scopes[*s],
                                sol,
                            ) {
                                return self.prop_ty(&res);
                            }
                            return Ty::Proof;
                        }
                    }
                    let held = self.held_in(&receiver, &call.callee);
                    if held.is_none() {
                        if let Some(field_ty) = self.field_type_in(&receiver, &call.callee) {
                            self.types.insert(addr(through_expr), field_ty.clone());
                            return self.call_trait(body, call, field_ty, call.name_pos);
                        }
                        self.errors.push(Error::unsupported(
                            call.name_pos,
                            "calling what a field gives",
                        ));
                        return self.unknown_call(body, call);
                    }
                    held.map(|h| (h, receiver))
                }
            },
            _ if through.is_some() => None,
            _ => self.function_in_field(body, call),
        };
        if let Some((held, receiver)) = &field {
            self.field_receivers.insert(addr(call), receiver.clone());
            if let Held::Items(items) = held {
                let given = self.value_call(body, call, items);
                self.value_calls.remove(&addr(call));
                return given;
            }
        }
        let in_field = through.or(match field {
            Some((Held::Named(g), _)) => Some(g),
            _ => None,
        });
        if let (Some((q, at)), None) = (&call.qualifier, in_field) {
            if let Some((e, alias_args)) = defs.enum_with_args_at(*at, q)
                && !body.names.iter().any(|(n, _)| n == q)
            {
                let merged = Defs::merge_enum_want(e, alias_args, want);
                let errors_before = self.errors.len();
                let ty = self.qualified_case(body, call, e, merged.as_ref().unwrap_or(want));
                self.mark_pure_call_comptime(body, call, &ty, errors_before);
                return ty;
            }
            let Some(k) = defs.trait_at(*at, q) else {
                if let Some((_, receiver)) = body.names.iter().rfind(|(n, _)| n == q) {
                    if let Some(field_ty) = self.field_type_in(receiver, &call.callee) {
                        self.field_receivers.insert(addr(call), receiver.clone());
                        return self.call_trait(body, call, field_ty, call.name_pos);
                    }
                    self.errors.push(Error::unsupported(
                        call.name_pos,
                        "calling what a field gives",
                    ));
                } else {
                    self.errors.push(
                        Error::new(*at, format!("there is no trait named `{q}`")).with_fix(
                            "to write a name after a module, import the module with `use`",
                        ),
                    );
                }
                return self.unknown_call(body, call);
            };
            let t = &defs.file.traits[k];
            let Some(fi) = traits::trait_function(t, name) else {
                self.errors.push(Error::new(
                    call.name_pos,
                    format!("`{q}` has no function named `{name}`"),
                ));
                return self.unknown_call(body, call);
            };
            return self.trait_call(body, call, k, fi, want);
        }
        if let Some((_, Ty::Struct(s, args))) = body.names.iter().rfind(|(n, _)| n == name)
            && call.qualifier.is_none()
            && let Some(items) = defs.env_items(*s, args)
        {
            let s = *s;
            let untyped = defs
                .env_lambda(s)
                .is_some_and(|(l, _)| leaves_a_type_out(l));
            self.free_args = untyped;
            let given = self.value_call(body, call, &items);
            if untyped {
                let passed = std::mem::take(&mut self.last_args);
                self.seen
                    .entry(s)
                    .or_default()
                    .push((call.pos, written_call(call), passed));
            }
            return given;
        }
        if let Some((_, Ty::Fn(items))) = body.names.iter().rfind(|(n, _)| n == name) {
            let items = items.clone();
            return self.value_call(body, call, &items);
        }
        if let Some((s, alias_args)) = defs.struct_with_args_at(call.name_pos, name) {
            let merged = Defs::merge_struct_want(s, alias_args, want);
            let errors_before = self.errors.len();
            let ty = self.construction(body, call, s, merged.as_ref().unwrap_or(want));
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if let Some((_, Ty::Struct(s, alias_args))) =
            body.scope.aliases.iter().find(|(n, _)| n == name)
        {
            let (s, alias_args) = (*s, alias_args.clone());
            self.alias_constructs.insert(addr(call));
            let merged = Defs::merge_struct_want(s, Some(alias_args), want);
            let errors_before = self.errors.len();
            let ty = self.construction(body, call, s, merged.as_ref().unwrap_or(want));
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if is_ending_call(call, "__eprint") {
            let mut print = Signature::print();
            // A server of the library that cannot listen says why to standard
            // error and ends the program, as a console that refuses a write
            // does, so the function that does it carries no `console`.
            if of_std(call.pos) {
                print.effects.clear();
            }
            self.arguments(body, call, &print, true, None, None);
            return Ty::Nothing;
        }
        if is_ending_call(call, "__end") {
            let end = Signature::end();
            self.arguments(body, call, &end, true, None, None);
            return Ty::Nothing;
        }
        if is_kernel(call) {
            return self.kernel(body, call);
        }
        if let Some(kind) = super::frames::kind(call) {
            return self.frames(body, call, kind, want);
        }
        if is_intrinsic(call) {
            let errors_before = self.errors.len();
            let ty = self.intrinsic(body, call);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if is_push(defs, call) {
            return self.push(body, call, want);
        }
        if is_freeze(defs, call) {
            return self.freeze(body, call, want);
        }
        if is_with_capacity(call) {
            return self.with_capacity(body, call, want);
        }
        if is_utf8(call) {
            let errors_before = self.errors.len();
            let ty = self.utf8(body, call);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if lists_and_text::is_boundary(defs, call) {
            return self.boundary(body, call);
        }
        if mut_parameters::is_old(defs, call) {
            return self.old(body, call);
        }
        if let Some(narrowing) = narrowing(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.narrow(body, call, narrowing, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if is_float_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.float_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_reduction_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.reduction_of(body, call);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_map_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.map_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_zeros_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.zeros_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_concat_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.concat_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_stack_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.stack_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if for_arrays::is_reshape_call(defs, call) {
            let errors_before = self.errors.len();
            let ty = self.reshape_of(body, call, want);
            self.mark_pure_call_comptime(body, call, &ty, errors_before);
            return ty;
        }
        if let (Some(effect), false) = (
            defs.effect_def_at(call.name_pos, name),
            defs.function(call.name_pos, name).is_some(),
        ) {
            return self.handler_call(body, call, effect);
        }
        if is_arena_call(defs, call) {
            return self.arena_call(body, call);
        }
        if is_gpu_cpu_call(defs, call) {
            return self.gpu_cpu_call(body, call);
        }
        // A name that holds the function `g` by the type `g` is called as `g` is.
        let name = match through {
            Some(g) => written_name(&defs.file.functions[g].name),
            None => name,
        };
        let named = in_field.or_else(|| {
            body.names
                .iter()
                .rfind(|(n, _)| n == name)
                .and_then(|(_, t)| match t {
                    Ty::Named(g) => Some(*g),
                    _ => None,
                })
        });
        if let Some(f) = named.or_else(|| defs.function(call.name_pos, name)) {
            if named.is_some() && self.passed_mut_to_function(body, call, f) {
                return self.unknown_call(body, call);
            }
            let sig = &defs.signatures[f];
            let is_splice_call =
                code::is_code_fn(defs, sig) && (!body.is_code_fn || body.in_code > 0);
            let unwrapped_sig = is_splice_call.then(|| code::unwrapped_signature(defs, sig));
            let sig = unwrapped_sig.as_ref().unwrap_or(sig);
            // `quiet` waits for tasks that no handle names, which the language
            // does not give a program: it is for the servers of the library.
            if matches!(written_name(name), "quiet" | "timed_out" | "limit")
                && defs.is_operation(f)
                && of_std(defs.file.functions[f].pos)
                && !of_std(call.pos)
            {
                self.errors.push(
                    Error::new(
                        call.name_pos,
                        format!(
                            "`{}` is for the library, since a program waits for a task by its handle",
                            written_name(name)
                        ),
                    )
                    .with_fix("`join` the handle of each task that is waited for"),
                );
                self.refusals += 1;
                return self.unknown_call(body, call);
            }
            if named.is_some() {
                self.named_calls.insert(addr(call), f);
                if call.args.len() < sig.params.len() {
                    self.errors.push(Error::unsupported(
                        call.pos,
                        "leaving out an argument of a function called by its type",
                    ));
                    return self.unknown_call(body, call);
                }
            }
            if self.effect_in_default(body, call, sig) {
                return self.unknown_call(body, call);
            }
            let refused = self.refusals;
            let refused_errors = self.errors.len();
            // A call that changes a value with `mut` gives back what it is
            // passed, which its arguments settle, and what its function gives,
            // which its place settles too: the part of what is wanted that
            // the places are given back to is not known. A mistake in the
            // arguments is the one mistake of the line.
            let gives_back = call.args.iter().any(|a| a.given_back);
            let placed = match want {
                Want::Ty(t) => Some(t),
                _ => None,
            };
            let is_print = defs.provided(f).is_some_and(|p| p.through.is_none());
            let subst_sig_owned;
            let sig = if sig_has_dyn_array(sig) {
                let (dim_subst, bad_dims) = self.call_dim_subst(body, call, sig);
                if !dim_subst.is_empty() || !bad_dims.is_empty() {
                    let mut s = sig.clone();
                    for (_, pt) in &mut s.params {
                        *pt = pt.scrub_dyn_vars(&bad_dims).subst_dims(&dim_subst);
                    }
                    s.gives = s.gives.scrub_dyn_vars(&bad_dims).subst_dims(&dim_subst);
                    subst_sig_owned = s;
                    &subst_sig_owned
                } else {
                    sig
                }
            } else {
                sig
            };
            let saved_splice = self.in_splice_call;
            self.in_splice_call = is_splice_call;
            let mut sol = self.arguments_defer_alloc(body, call, sig, is_print, None, placed);
            self.in_splice_call = saved_splice;
            if !call.type_args.is_empty() {
                let arity = sig.scope.names.len();
                if call.type_args.len() != arity {
                    self.errors.push(Error::new(
                        call.pos,
                        format!(
                            "`{name}` takes {}, and this gives {}",
                            count(arity, "type"),
                            call.type_args.len()
                        ),
                    ));
                } else {
                    let mut types: Vec<Ty> = Vec::new();
                    let mut ok = true;
                    for e in &call.type_args {
                        let Some(t) = traits::expr_type(e) else {
                            self.errors.push(Error::new(e.pos(), "this is not a type"));
                            ok = false;
                            break;
                        };
                        types.push(defs.resolve(&t, body.scope, &mut self.errors));
                    }
                    if ok {
                        for (i, t) in types.iter().enumerate() {
                            if t.unknown() {
                                continue;
                            }
                            match &sol[i] {
                                None => sol[i] = Some(t.clone()),
                                Some(s) if agrees(s, t) => {}
                                Some(_) => self.errors.push(Error::new(
                                    call.type_args[i].pos(),
                                    format!(
                                        "the type written for `{name}` is not the type its arguments give"
                                    ),
                                )),
                            }
                        }
                        self.type_args.insert(addr(call), types);
                    }
                }
            }
            if let Some(t) = placed {
                seed(&sig.gives, t, &mut sol);
            }
            if gives_back && self.errors.len() > refused_errors {
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], refused_errors);
                return Ty::Unknown;
            }
            if name == "spawn" && of_std(defs.file.functions[f].pos) {
                self.child_assigns(body, call);
            }
            let before_widen = sol.clone();
            let preserve = traits::mut_type_params(&defs.file.functions[f], sig);
            defs.widen_bounds(&sig.scope.requires, &mut sol, body.scope, &preserve);
            if sol != before_widen
                && let Some(places) = params_of(&sig.params, sig.by_position(), &call.args)
            {
                for (arg, at) in call.args.iter().zip(places) {
                    let from = sig.params[at].1.solved(&before_widen);
                    let to = sig.params[at].1.solved(&sol);
                    if from == to {
                        continue;
                    }
                    if let (Ty::Int(_), Ty::Int(wide)) = (&from, &to) {
                        self.widened.insert(addr(&arg.value), *wide);
                    } else if list_stride_changes(defs, &from, &to) {
                        self.errors.push(Error::new(
                            arg.value.pos(),
                            format!(
                                "this gives {}, where {} is needed",
                                defs.describe(&from, body.scope),
                                defs.describe(&to, body.scope)
                            ),
                        ));
                    }
                }
            }
            defs.complete_outs(&sig.scope.requires, &mut sol, body.scope);
            for (i, d) in sig.param_defaults.iter().enumerate() {
                if let (None, Some(d)) = (&sol[i], d) {
                    let ty = d.solved(&sol);
                    sol[i] = (!ty.unknown()).then_some(ty);
                }
            }
            if self.refusals != refused
                || (!is_splice_call && self.function_for_parameter(&sol, call.pos))
            {
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], refused_errors);
                return Ty::Unknown;
            }
            for r in &sig.scope.requires {
                let types: Vec<Ty> = r.types.iter().map(|t| t.partial(&sol)).collect();
                if types
                    .iter()
                    .zip(&defs.outs[r.of])
                    .any(|(t, out)| !out && t.unknown())
                {
                    continue;
                }
                match defs.meets_requirement(r, &types, body.scope, &mut Vec::new()) {
                    Found::No => {
                        self.errors
                            .push(defs.requirement_error(call.pos, r, &types, body.scope, name));
                    }
                    Found::Two(a, b) => self.errors.push(defs.ambiguous(call.pos, a, b)),
                    Found::Yes(..) | Found::Unknown => {}
                }
            }
            if self.errors.len() == refused_errors
                && !(matches!(want, Want::Ty(Ty::Unknown)) && !self.errors.is_empty())
            {
                let generics = &defs.file.functions[f].generics;
                let mut missing = false;
                for (p, g) in generics.iter().enumerate() {
                    let only_in_out_requires = !sig.gives.mentions(p)
                        && sig.scope.requires.iter().any(|r| {
                            r.types
                                .iter()
                                .zip(&defs.outs[r.of])
                                .any(|(t, out)| *out && t.mentions(p))
                        });
                    let return_only = !is_splice_call
                        && !code::is_code_fn(defs, &defs.signatures[f])
                        && sig.gives.mentions(p);
                    if sol[p].is_none()
                        && !sig.scope.invalid[p]
                        && !sig.params.iter().any(|(_, t)| t.mentions(p))
                        && !generics[..p].iter().any(|h| h.name == g.name)
                        && (only_in_out_requires || return_only)
                    {
                        self.errors.push(Error::new(
                            call.pos,
                            format!(
                                "cannot tell what `{}` is for `{}`",
                                g.name,
                                written_name(name)
                            ),
                        ));
                        missing = true;
                    }
                }
                if missing {
                    self.finish_call_comptime(
                        body,
                        call,
                        sig,
                        None,
                        &Ty::Unknown,
                        &[],
                        refused_errors,
                    );
                    return Ty::Unknown;
                }
            }
            self.contract_call(body, call, &defs.file.functions[f], sig);
            self.check_compound_proof_args(body, call, &defs.file.functions[f], sig);
            self.call_decreases(body, call, f, sig);
            // A division that wraps is of a divisor that is not zero, and never on `Secret`.
            if matches!(written_name(name), "wrapping_div" | "wrapping_rem")
                && of_std(defs.file.functions[f].pos)
                && self.errors.len() == refused_errors
            {
                let ty = sig
                    .params
                    .first()
                    .map(|(_, t)| t.solved(&sol))
                    .unwrap_or(Ty::Unknown);
                self.wrapping_division(body, call, sig, &ty);
            }
            if matches!(
                written_name(name),
                "saturating_add" | "saturating_sub" | "saturating_mul" | "is_zero"
            ) && of_std(defs.file.functions[f].pos)
                && self.errors.len() == refused_errors
            {
                self.check_std_secret_call(body, call, sig, &sol);
            }
            let gives = sig.gives.solved(&sol);
            if defs.random_fill_kind(f).is_some()
                && let Want::Ty(wanted @ (Ty::Array(of, _) | Ty::Matrix(of, _))) = want
            {
                if matches!(of.first(), Some(Ty::Float(_))) {
                    return wanted.clone();
                }
                if of.first().is_some_and(|t| !t.unknown()) {
                    self.errors.push(Error::new(
                        call.pos,
                        format!(
                            "`{}` fills an array of floats, and `{}` has `{}` elements",
                            written_name(&defs.file.functions[f].name),
                            defs.text(wanted, body.scope),
                            defs.text(&of[0], body.scope),
                        ),
                    ));
                    return Ty::Unknown;
                }
            }
            if gives_back && self.kept_mistake(body, call, &defs.file.functions[f], &gives) {
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], refused_errors);
                return Ty::Unknown;
            }
            if let Some(i) = sig.gives_param {
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], refused_errors);
                let res = self.argument_function(body, call, sig, &sol, i);
                if matches!(res, Ty::Fn(_)) {
                    let forwarding_return = matches!(want, Want::Ty(Ty::Fn(_)))
                        && body.f.is_some_and(|owner| {
                            defs.returned_parameter(owner, body.scope).is_some()
                        });
                    if !forwarding_return {
                        self.errors.push(Error::new(call.pos, WHICH_FUNCTION));
                        return Ty::Unknown;
                    }
                }
                return res;
            }
            if let (false, Ty::Struct(u, mut held)) = (sig.gives_held.is_empty(), gives.clone()) {
                // The functions of parameters are those of the arguments.
                let first = held.len() - defs.implicit[u];
                let mut refused_dup: Vec<usize> = Vec::new();
                for &(at, i) in &sig.gives_held {
                    let (named, value) = self.argument_named(body, call, sig, &sol, i);
                    match named {
                        Ok(Ty::Named(g)) => {
                            self.stored_effects(value, g, "the type of the result it is stored in");
                            held[first + at] = Ty::Named(g);
                        }
                        Ok(closure @ Ty::Struct(e, _)) if defs.env_lambda(e).is_some() => {
                            if sig.duplicates_param(i)
                                && !ownership::copies(defs, body.scope, &closure)
                            {
                                if !refused_dup.contains(&i) {
                                    refused_dup.push(i);
                                    self.errors.push(Error::new(
                                        value.pos(),
                                        format!(
                                            "this lambda captures a value without `Copy`, and `{name}` stores it more than once"
                                        ),
                                    ));
                                }
                                self.finish_call_comptime(
                                    body,
                                    call,
                                    sig,
                                    None,
                                    &Ty::Unknown,
                                    &[],
                                    refused_errors,
                                );
                                return Ty::Unknown;
                            }
                            held[first + at] = closure;
                        }
                        Ok(Ty::Fn(_))
                            if matches!(
                                want,
                                Want::Ty(Ty::Struct(w_u, w_args))
                                    if *w_u == u && w_args.get(first + at) == Some(&Ty::Nothing)
                            ) =>
                        {
                            held[first + at] = Ty::Nothing;
                        }
                        Err(msg) => {
                            if let Some(msg) = msg {
                                self.errors.push(Error::new(value.pos(), msg));
                            }
                            self.finish_call_comptime(
                                body,
                                call,
                                sig,
                                None,
                                &Ty::Unknown,
                                &[],
                                refused_errors,
                            );
                            return Ty::Unknown;
                        }
                        Ok(_) => {
                            self.errors.push(Error::new(value.pos(), WHICH_FUNCTION));
                            self.finish_call_comptime(
                                body,
                                call,
                                sig,
                                None,
                                &Ty::Unknown,
                                &[],
                                refused_errors,
                            );
                            return Ty::Unknown;
                        }
                    }
                }
                self.finish_call_comptime(body, call, sig, None, &Ty::Unknown, &[], refused_errors);
                return Ty::structure(u, held);
            }
            let type_args: Vec<Ty> = sol.iter().flatten().cloned().collect();
            if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                let full_args: Vec<Ty> = sol
                    .iter()
                    .map(|t| t.clone().unwrap_or(Ty::Unknown))
                    .collect();
                self.resolved_calls.insert(
                    addr(call),
                    ResolvedCall::Direct(Template::Free(f), full_args),
                );
            }
            self.finish_call_comptime(
                body,
                call,
                sig,
                Some(&defs.file.functions[f]),
                &gives,
                &type_args,
                refused_errors,
            );
            if is_splice_call
                && body.in_code == 0
                && self.errors.len() == refused_errors
                && let Some(owner) = body.owner
            {
                self.record_expect_call_ok_fact(body, call, f);
                self.code_calls.push(code::CodeCallSite {
                    owner,
                    call_pos: call.pos,
                    call_end: call.end,
                    callee: f,
                    type_args: sol
                        .iter()
                        .map(|t| t.clone().unwrap_or(Ty::Unknown))
                        .collect(),
                });
            }
            return gives;
        }
        let mut of: Vec<(usize, usize)> = defs.trait_fns_at(call.name_pos, name).collect();
        if let [(k, _)] = of[..] {
            of.extend(defs.rivals(k, name, call.pos));
        }
        match of.as_slice() {
            [(k, fi)] => self.trait_call(body, call, *k, *fi, want),
            of if !of.is_empty() => {
                let traits: Vec<&str> = (of.iter())
                    .map(|(k, _)| written_name(&defs.file.traits[*k].name))
                    .collect();
                let fixes: Vec<String> = traits.iter().map(|t| format!("`{t}.{name}`")).collect();
                self.errors.push(
                    Error::new(
                        call.pos,
                        format!("`{name}` is a function of {}", names(&traits)),
                    )
                    .with_fix(format!("write {}", fixes.join(" or "))),
                );
                self.unknown_call(body, call)
            }
            _ => {
                if let Some(given) = self.left_out_numbers(body, call, want) {
                    return given;
                }
                if call.qualifier.is_none()
                    && call.through.is_none()
                    && let Some((_, ty)) = body.names.iter().rfind(|(n, _)| n == name)
                    && !matches!(ty, Ty::Fn(_) | Ty::Named(_) | Ty::Unknown | Ty::Proof)
                {
                    let receiver_ty = ty.clone();
                    return self.call_trait(body, call, receiver_ty, call.name_pos);
                }
                if is_device_call(defs, call) && body.names.iter().all(|(n, _)| n != name) {
                    return self.device_call(body, call, want);
                }
                // What is not known was reported where it was bound.
                if !matches!(
                    body.names.iter().rfind(|(n, _)| n == name),
                    Some((_, Ty::Unknown))
                ) {
                    let prelude_of = defs.prelude_trait_fns(name);
                    if !prelude_of.is_empty() {
                        let traits: Vec<&str> = prelude_of
                            .iter()
                            .map(|(k, _)| written_name(&defs.file.traits[*k].name))
                            .collect();
                        let fixes: Vec<String> =
                            traits.iter().map(|t| format!("`{t}.{name}`")).collect();
                        self.errors.push(
                            Error::new(
                                call.pos,
                                format!("`{name}` is a function of {}", names(&traits)),
                            )
                            .with_fix(format!("write {}", fixes.join(" or "))),
                        );
                    } else {
                        self.errors.push(Error::new(
                            call.pos,
                            format!("there is no function named `{}`", written_name(name)),
                        ));
                    }
                }
                self.unknown_call(body, call)
            }
        }
    }

    /// Before a lambda is checked against the function a trait's function
    /// takes, gives the types that are not yet known but which the
    /// implementation the known ones choose fixes: its `out` types, and the
    /// type the call gives when the call's value is what is wanted. Gives
    /// whether an implementation was not found, which is reported.
    pub(super) fn completed(
        &mut self,
        body: &Body,
        call: &Call,
        (k, want): (usize, &Want),
        sig: &Signature,
        sol: &mut [Option<Ty>],
    ) -> bool {
        let defs = self.defs;
        let outs = &defs.outs[k];
        // The type the call gives is that of what the lambda gives, so it
        // may be known only from what is wanted.
        let gives = match &sig.gives {
            Ty::Param(r) if !outs[*r] => Some(*r),
            _ => None,
        };
        if let (Some(r), Want::Ty(wanted)) = (gives, want)
            && sol[r].is_none()
            && !wanted.unknown()
        {
            sol[r] = Some(wanted.clone());
        }
        if (sol.iter().zip(outs).enumerate())
            .any(|(i, (t, out))| !out && t.is_none() && Some(i) != gives)
        {
            return false;
        }
        let types: Vec<Ty> = sol
            .iter()
            .map(|t| t.as_ref().map_or(Ty::Unknown, Ty::concrete))
            .collect();
        match defs.fitting(k, &types) {
            Some(all) => {
                for (t, a) in sol.iter_mut().zip(all) {
                    if a != Ty::Unknown {
                        t.get_or_insert(a);
                    }
                }
                false
            }
            None => {
                self.errors
                    .push(self.no_implementation(body, call, k, &types));
                true
            }
        }
    }

    /// Marks a pure constructor, enum case, or built-in call as compile-time-known
    /// when all its arguments are compile-time-known and its result is immutable.
    pub(super) fn mark_pure_call_comptime(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        gives: &Ty,
        errors_before: usize,
    ) {
        if self.errors.len() == errors_before
            && !body.contract
            && is_comptime_immutable(self.defs, gives)
            && call.args.iter().all(|a| {
                !matches!(a.value, Expr::Lambda(_))
                    && !a.given_back
                    && body.comptime_known.contains(&addr(&a.value))
            })
        {
            body.comptime_known.insert(addr(call));
            if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                self.comptime_known.insert(addr(call));
            }
        }
    }

    /// Checks the effects and the arguments of a call of a function with
    /// this signature, and gives the type each of its type parameters
    /// stands for, where the arguments say.
    /// Collects candidate types for `param_ty` from every `impl` (and in-scope
    /// `requires` bound) of trait `k` consistent with the already-solved trait
    /// parameters and the call's expected result type `call_want`.
    fn trait_arg_candidates(
        &self,
        body: &Body<'a>,
        k: usize,
        signature: &Signature,
        sol: &[Option<Ty>],
        call_want: &Want,
        param_ty: &Ty,
    ) -> Vec<Ty> {
        let defs = self.defs;
        let outs = &defs.outs[k];
        let n = outs.len();
        let mut known: Vec<Option<Ty>> = sol.iter().take(n).cloned().collect();
        known.resize(n, None);
        if let Want::Ty(
            needed @ (Ty::Int(_)
            | Ty::Float(_)
            | Ty::Text
            | Ty::Nothing
            | Ty::Enum(..)
            | Ty::Struct(..)
            | Ty::Tuple(_)
            | Ty::Param(_)),
        ) = call_want
        {
            let mut wanted = vec![None; sol.len().max(n)];
            unify(&signature.gives, needed, &mut wanted);
            for ((t, w), out) in known.iter_mut().zip(wanted).zip(outs) {
                if t.is_none() && !out {
                    *t = w;
                }
            }
        }
        if !known.iter().any(Option::is_some) {
            return Vec::new();
        }
        let sig_params = signature.scope.names.len().max(n);
        let mut cands = Vec::new();
        for &i in &defs.impls_of[k] {
            let Some(info) = &defs.impls[i] else {
                continue;
            };
            if !info.chosen || info.scope.invalid.contains(&true) {
                continue;
            }
            let mut impl_sol = vec![None; info.scope.names.len()];
            let fits = info
                .args
                .iter()
                .zip(&known)
                .all(|(pattern, given)| match given {
                    Some(g) => unify(pattern, g, &mut impl_sol),
                    None => true,
                });
            if !fits {
                continue;
            }
            let mut impl_args: Vec<Ty> = info.args.iter().map(|a| a.partial(&impl_sol)).collect();
            impl_args.resize(sig_params, Ty::Unknown);
            let cand = param_ty.subst(&impl_args);
            if cand != Ty::Unknown {
                cands.push(cand);
            }
        }
        for req in &body.scope.requires {
            if req.of != k || req.types.len() < n {
                continue;
            }
            let fits = req
                .types
                .iter()
                .zip(&known)
                .all(|(r_ty, given)| match given {
                    Some(g) => agrees(r_ty, g),
                    None => true,
                });
            if !fits {
                continue;
            }
            let mut req_args = req.types.clone();
            req_args.resize(sig_params, Ty::Unknown);
            let cand = param_ty.subst(&req_args);
            if cand != Ty::Unknown {
                cands.push(cand);
            }
        }
        cands
    }

    /// Whether `call` has a type parameter that only appears in its return type
    /// (and is not given in brackets), or wraps such a call in a single-argument
    /// generic call, so checking it before other arguments settle the expected
    /// type cannot resolve its type arguments.
    fn call_needs_expected(&self, body: &Body<'a>, call: &Call) -> bool {
        self.call_needs_expected_depth(body, call, 0)
    }

    fn call_needs_expected_depth(&self, body: &Body<'a>, call: &Call, depth: u8) -> bool {
        if depth >= 4
            || !call.type_args.is_empty()
            || call.through.is_some()
            || call.base().is_some()
        {
            return false;
        }
        let name = call.callee.as_str();
        // Type constructors (structs/enums) start with an uppercase letter and
        // never have return-only function type parameters.
        if written_name(name).starts_with(|c: char| c.is_ascii_uppercase()) {
            return false;
        }
        let defs = self.defs;
        let has_return_only = |sig: &Signature, outs: Option<&[bool]>| -> bool {
            if sig.scope.names.is_empty() {
                return false;
            }
            (0..sig.scope.names.len()).any(|p| {
                let is_out = outs.and_then(|o| o.get(p).copied()).unwrap_or(false);
                let in_out_bound = sig.scope.requires.iter().any(|r| {
                    r.types
                        .iter()
                        .zip(&defs.outs[r.of])
                        .any(|(t, out)| *out && t.mentions(p))
                });
                !is_out
                    && !in_out_bound
                    && sig.gives.mentions(p)
                    && !sig.params.iter().any(|(_, t)| t.mentions(p))
            })
        };
        let single_arg_needs_expected = || {
            matches!(
                call.args.as_slice(),
                [only] if matches!(&only.value, Expr::Call(_))
            ) && match &call.args[0].value {
                Expr::Call(inner) => self.call_needs_expected_depth(body, inner, depth + 1),
                _ => false,
            }
        };
        if let Some((q, at)) = &call.qualifier {
            if let Some(k) = defs.trait_at(*at, q)
                && let Some(fi) = traits::trait_function(&defs.file.traits[k], name)
            {
                let sig = &defs.trait_sigs[k][fi];
                return has_return_only(sig, Some(&defs.outs[k]))
                    || (!sig.scope.names.is_empty() && single_arg_needs_expected());
            }
            return false;
        }
        if body.names.iter().any(|(n, _)| n == name) {
            return false;
        }
        if let Some(f) = defs.function(call.name_pos, name) {
            let sig = &defs.signatures[f];
            let unwrapped;
            let sig = if code::is_code_fn(defs, sig) && (!body.is_code_fn || body.in_code > 0) {
                unwrapped = code::unwrapped_signature(defs, sig);
                &unwrapped
            } else {
                sig
            };
            return has_return_only(sig, None)
                || (!sig.scope.names.is_empty() && single_arg_needs_expected());
        }
        let mut of = defs.trait_fns_at(call.name_pos, name);
        if let (Some((k, fi)), None) = (of.next(), of.next()) {
            let sig = &defs.trait_sigs[k][fi];
            return has_return_only(sig, Some(&defs.outs[k]))
                || (!sig.scope.names.is_empty() && single_arg_needs_expected());
        }
        false
    }

    /// Whether `expr` is an enum shorthand (`.none`, `.some(x)`) or a
    /// qualified generic enum case (`Option.none`, `Option.some(x)`,
    /// `Result.ok(x)`) whose enum type or generic arguments can be inferred
    /// from the peer operand of a comparison.
    fn enum_operand_needs_expected(&self, body: &Body<'a>, expr: &Expr) -> bool {
        let has_unfixed_generics = |e: usize, alias_args: Option<Vec<Ty>>| -> bool {
            let n = self.defs.file.enums[e].generics.len();
            n > 0
                && alias_args
                    .as_ref()
                    .is_none_or(|args| args.len() < n || args.iter().any(Ty::unknown))
        };
        match expr {
            Expr::Case { .. } => true,
            Expr::Field { of, .. } => self
                .defs
                .qualified_case(of, &body.names)
                .is_some_and(|(e, alias_args)| has_unfixed_generics(e, alias_args)),
            Expr::Call(inner)
                if inner.through.is_none()
                    && inner.type_args.is_empty()
                    && let Some((q, at)) = &inner.qualifier
                    && !body.names.iter().any(|(n, _)| n == q) =>
            {
                self.defs
                    .enum_with_args_at(*at, q)
                    .is_some_and(|(e, alias_args)| has_unfixed_generics(e, alias_args))
            }
            _ => false,
        }
    }

    pub(super) fn arguments(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        signature: &Signature,
        is_print: bool,
        via: Option<(usize, &Want)>,
        placed: Option<&Ty>,
    ) -> Vec<Option<Ty>> {
        let outer = self.using.replace(call.callee.clone());
        let given = self.arguments_of(body, call, signature, is_print, via, placed, false);
        self.using = outer;
        given
    }

    /// Like `arguments`, but defers checking `<Alloc>` when `<Alloc>` is the
    /// signature's only effect so the caller can discharge it if all inputs
    /// are compile-time-known and the result is immutable.
    pub(super) fn arguments_defer_alloc(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        signature: &Signature,
        is_print: bool,
        via: Option<(usize, &Want)>,
        placed: Option<&Ty>,
    ) -> Vec<Option<Ty>> {
        let outer = self.using.replace(call.callee.clone());
        let given = self.arguments_of(body, call, signature, is_print, via, placed, true);
        self.using = outer;
        given
    }

    #[allow(clippy::too_many_arguments)]
    fn arguments_of(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        signature: &Signature,
        is_print: bool,
        via: Option<(usize, &Want)>,
        placed: Option<&Ty>,
        defer_alloc: bool,
    ) -> Vec<Option<Ty>> {
        let vars = &signature.scope;
        // What the place of the call's result says the type parameters are,
        // which only a literal that nothing else decides takes.
        let mut from_place: Vec<Option<Ty>> = vec![None; vars.names.len()];
        if let Some(t) = placed {
            seed(&signature.gives, t, &mut from_place);
        }
        let mut sol: Vec<Option<Ty>> = match self.seeded.take() {
            Some(seeded) if seeded.len() == vars.names.len() => seeded,
            _ => vec![None; vars.names.len()],
        };
        let comparing = call.args.len() == 2
            && matches!(&call.qualifier, Some((q, _)) if q == "Ord" || q == "Eq")
            && matches!(call.callee.as_str(), "compare" | "eq");
        let is_alloc_only =
            !signature.effects.is_empty() && signature.effects.iter().all(Effect::is_alloc);
        if !(defer_alloc && is_alloc_only) {
            for effect in &signature.effects {
                self.needs(
                    body,
                    effect,
                    call.pos,
                    &format!("`{}`", written_name(&call.callee)),
                );
            }
        }
        // A type parameter may be widened to a wider range given by a later
        // argument only when it is not an `out` trait parameter and every
        // parameter mentioning it is a non-`mut` bare type parameter.
        let mut can_widen_param = vec![true; vars.names.len()];
        if let Some((k, _)) = via {
            for (p, &out) in self.defs.outs[k].iter().enumerate() {
                if out && p < can_widen_param.len() {
                    can_widen_param[p] = false;
                }
            }
        }
        for (i, (_, ty)) in signature.params.iter().enumerate() {
            let is_mut = signature.mutable.get(i).copied().unwrap_or(false);
            if is_mut || !matches!(ty, Ty::Param(_)) {
                for (p, allow) in can_widen_param.iter_mut().enumerate() {
                    if ty.mentions(p) {
                        *allow = false;
                    }
                }
            }
        }
        // Matched non-`mut` arguments for direct generic parameters, so that
        // earlier narrower arguments can be recorded in `self.widened` if a
        // later argument widens `sol[p]`.
        let mut matched_int_params: Vec<(usize, &Expr)> = Vec::new();
        let mut given: Vec<bool> = vec![false; signature.params.len()];
        // The whole number literals whose type is not known when they are
        // reached, which are checked after the other arguments, with the
        // place of the parameter each is for.
        let mut deferred: Vec<(usize, &Expr, bool)> = Vec::new();
        let errors_before = self.errors.len();
        let mut lambdas: Vec<(usize, &Lambda)> = Vec::new();
        // An argument that needs the type the others say is checked after them,
        // so a call that waits would be checked after it.
        let needs_others = (call.args.iter()).any(|a| {
            matches!(a.value, Expr::Lambda(_) | Expr::List { .. })
                || self.enum_operand_needs_expected(body, &a.value)
        });
        // How many parameters take an argument by position, and how many of
        // them a block after the call leaves to arguments written in the
        // parentheses.
        let by_position = signature.named_from.unwrap_or(signature.params.len());
        let in_splice = self.in_splice_call;
        let takes_fn = |t: &Ty| {
            matches!(t, Ty::Fn(_) | Ty::Unknown) || (in_splice && matches!(t, Ty::Param(_)))
        };
        let block = by_position > 0
            && call.args.iter().any(|a| a.after)
            && takes_fn(&signature.params[by_position - 1].1);
        let positional = by_position - usize::from(block);
        let mut named = false;
        // Whether an argument named a parameter there is not. The mistake is
        // one, so a parameter written as a pattern, which no name can reach,
        // is not also reported missing.
        let mut unknown = false;
        let mut too_many = false;
        let mut next = 0;
        for arg in &call.args {
            // An argument `print` does not take yet is not looked into.
            let mut look_into = true;
            // The parameter the argument is for, if it is for one.
            let mut param = None;
            let callee = &call.callee;
            if arg.after {
                // A lambda after a call is for its last parameter before `;`.
                let last = by_position.checked_sub(1);
                let error = match last {
                    None if signature.params.is_empty() => Some(format!(
                        "`{callee}` takes no arguments, so no lambda goes after the call"
                    )),
                    None => Some(format!(
                        "no lambda goes after a call of `{callee}`, as every parameter of it is given by name"
                    )),
                    Some(i) if !takes_fn(&signature.params[i].1) => {
                        // The parameter is not then reported missing.
                        given[i] = true;
                        let last = if by_position < signature.params.len() {
                            "last parameter before the `;`"
                        } else {
                            "last parameter"
                        };
                        Some(format!(
                            "a lambda after a call is for its last parameter, and {}, the {last} \
                             of `{callee}`, takes no function",
                            param_words(&signature.params[i].0, i)
                        ))
                    }
                    Some(i) if given[i] => Some(format!(
                        "the {} argument is given twice",
                        param_words(&signature.params[i].0, i)
                    )),
                    Some(i) => {
                        given[i] = true;
                        param = Some(i);
                        None
                    }
                };
                if let Some(message) = error {
                    self.errors.push(Error::new(arg.value.pos(), message));
                    self.refusals += 1;
                    continue;
                }
            } else {
                match &arg.name {
                    None if named => self.errors.push(
                        Error::new(
                            arg.value.pos(),
                            "an argument by position comes after a named one",
                        )
                        .with_fix("name it, or move it before the named arguments"),
                    ),
                    None if next < positional => {
                        given[next] = true;
                        param = Some(next);
                        next += 1;
                    }
                    None if signature
                        .named_from
                        .is_some_and(|k| k + (next - positional) < given.len()) =>
                    {
                        // The argument fills a parameter that is given by name.
                        let i = signature.named_from.expect("checked") + (next - positional);
                        next += 1;
                        look_into = false;
                        given[i] = true;
                        let name = &signature.params[i].0;
                        self.errors.push(
                            Error::new(
                                arg.value.pos(),
                                format!("`{name}` of `{callee}` is given by name"),
                            )
                            .with_fix(format!(
                                "write `{}`",
                                self.call_by_name(call, signature, positional)
                            )),
                        );
                    }
                    None if is_print && signature.params.len() == 1 => {
                        look_into = false;
                        if !too_many {
                            self.errors.push(Error::unsupported(
                                arg.value.pos(),
                                "the `end` and `to` arguments of `print`",
                            ));
                        }
                        too_many = true;
                    }
                    None => {
                        if !too_many {
                            self.errors.push(Error::new(
                                arg.value.pos(),
                                format!(
                                    "`{}` takes {} arguments, and this is one more",
                                    call.callee,
                                    given.len()
                                ),
                            ));
                        }
                        too_many = true;
                    }
                    Some((name, pos)) => {
                        named = true;
                        match signature.params.iter().position(|(p, _)| p == name) {
                            Some(i) if given[i] => self.errors.push(Error::new(
                                *pos,
                                format!("`{name}` of `{callee}` is given twice"),
                            )),
                            Some(i) => {
                                given[i] = true;
                                param = Some(i);
                            }
                            None if is_print
                                && signature.params.len() == 1
                                && (name == "end" || name == "to") =>
                            {
                                look_into = false;
                                self.errors.push(Error::unsupported(
                                    *pos,
                                    "the `end` and `to` arguments of `print`",
                                ));
                            }
                            None => {
                                unknown = true;
                                self.errors.push(Error::new(
                                    *pos,
                                    format!("`{}` has no parameter named `{name}`", call.callee),
                                ))
                            }
                        }
                    }
                }
            }
            if !look_into {
                continue;
            }
            if let (Some(i), Expr::Lambda(l)) = (param, &arg.value) {
                let pattern = &signature.params[i].1;
                let generic_closure = matches!(pattern, Ty::Param(p)
                    if !vars.requires.iter().any(|r| r.of == self.defs.function && r.types.contains(&Ty::Param(*p))))
                    && self.defs.env_of(l).is_some()
                    && !leaves_a_type_out(l)
                    && !l.params.is_empty();
                if !takes_fn(pattern) && !generic_closure {
                    let needed = self.defs.describe_pattern(pattern, &sol, vars, body.scope);
                    // A lambda has no name, so it has no `Function`.
                    let named = matches!(pattern, Ty::Param(p) if vars.requires.iter().any(
                        |r| r.of == self.defs.function && r.types.contains(&Ty::Param(*p))));
                    let message = if named {
                        "this is a lambda, and `Function` is given to a function with a name"
                            .to_string()
                    } else {
                        format!("this is a lambda, where {needed} is needed")
                    };
                    self.errors.push(Error::new(l.pos, message));
                    continue;
                }
            }
            if let (Some(via), Some(_), Expr::Lambda(_)) = (via, param, &arg.value)
                && !self.no_impl
            {
                self.no_impl = self.completed(body, call, via, signature, &mut sol);
            }
            // A lambda's parameters take any `out` type determined by earlier
            // arguments, and then the default of a type that nothing settled.
            if let (Some(i), Expr::Lambda(_)) = (param, &arg.value) {
                if !signature.scope.requires.is_empty() {
                    self.defs
                        .complete_outs(&signature.scope.requires, &mut sol, body.scope);
                }
                for (p, d) in signature.param_defaults.iter().enumerate() {
                    if let (None, Some(d), true) = (&sol[p], d, signature.params[i].1.mentions(p)) {
                        let ty = d.solved(&sol);
                        sol[p] = (!ty.unknown()).then_some(ty);
                    }
                }
            }
            let quiet = self.no_impl || matches!(via, Some((_, Want::Ty(Ty::Unknown))));
            let wanted = match param {
                Some(_) if quiet => Want::Ty(Ty::Unknown),
                Some(i) if signature.proofs.get(i).copied().unwrap_or(false) => Want::Proof,
                Some(i) => match signature.params[i].1.partial(&sol) {
                    // A type that is not known yet is not one a mistake
                    // already explains.
                    Ty::Unknown if signature.params[i].1 != Ty::Unknown => Want::Any,
                    t => Want::Ty(t),
                },
                None => Want::Ty(Ty::Unknown),
            };
            let mut used_fallback_hint = false;
            let wanted = if self.in_splice_call
                && let (Some(i), Expr::Lambda(l)) = (param, &arg.value)
                && matches!(signature.params[i].1, Ty::Param(_))
                && matches!(wanted, Want::Any | Want::Ty(Ty::Unknown))
            {
                Want::Ty(Ty::Fn(vec![Ty::Unknown; l.params.len() + 1]))
            } else if matches!(wanted, Want::Any)
                && let Some(hint) = self.fallback_lhs_want.take()
            {
                used_fallback_hint = true;
                Want::Ty(hint)
            } else {
                wanted
            };
            // A block whose type nothing else settles is of the type the place
            // of the call needs, as the value of a function is.
            let wanted = match (param, &arg.value, &wanted) {
                (Some(i), Expr::Lambda(_), Want::Ty(Ty::Fn(items)))
                    if items.last().is_some_and(Ty::unknown) =>
                {
                    match signature.params[i].1.partial(&from_place) {
                        Ty::Fn(placed)
                            if placed.last().is_some_and(|t| !t.unknown())
                                && placed.len() == items.len() =>
                        {
                            let mut items = items.clone();
                            *items.last_mut().expect("a result") =
                                placed.last().cloned().expect("a result");
                            Want::Ty(Ty::Fn(items))
                        }
                        _ => wanted,
                    }
                }
                _ => wanted,
            };
            let arg_is_mut = arg.mutable.is_some()
                || param.is_some_and(|i| signature.mutable.get(i).copied().unwrap_or(false));
            if let (Some(i), Want::Any) = (param, &wanted)
                && (matches!(arg.value, Expr::Number { .. })
                    || float_written(&arg.value)
                    || matches!(&arg.value, Expr::Match(m) if literal_blocks(m)))
            {
                deferred.push((i, &arg.value, arg_is_mut));
                continue;
            }
            // A call whose result a literal in it may decide, for a parameter
            // nothing says the type of yet, waits for the other arguments,
            // unless one of them needs what the earlier ones say. A call whose
            // own type arguments depend on an expected type always waits until
            // other arguments have settled the parameter type, unless an
            // enclosing `try` or `??` already supplied a direct hint.
            if let (Some(i), Expr::Call(inner)) = (param, &arg.value)
                && !used_fallback_hint
            {
                let want_has_unknown = matches!(wanted, Want::Any)
                    || matches!(&wanted, Want::Ty(t) if *t != Ty::Unknown && t.unknown());
                if (matches!(wanted, Want::Any) && !needs_others)
                    || (want_has_unknown && self.call_needs_expected(body, inner))
                {
                    deferred.push((i, &arg.value, arg_is_mut));
                    continue;
                }
            }
            // A list written out whose element type is not settled yet, or on
            // either side of a comparison (`==`, `!=`, `<`, `<=`, `>`, `>=`) so
            // the other operand's `List[T]` / `Slice[T]` / `[N]T` type propagates
            // bidirectionally (e.g. `[3, 4, 3] == list_fn()` or `[] == list_fn()`).
            if let (Some(i), Expr::List { .. }) = (param, &arg.value)
                && (matches!(&wanted, Want::Ty(t) if *t != Ty::Unknown && t.unknown())
                    || (comparing && matches!(wanted, Want::Any)))
            {
                deferred.push((i, &arg.value, arg_is_mut));
                continue;
            }
            // An enum shorthand (`.none`, `.some(x)`) or unannotated generic
            // enum case (`Option.none`, `Option.some(x)`, `Result.ok(x)`) on
            // either side of a comparison waits so the other operand's enum
            // type and type arguments propagate bidirectionally.
            if comparing
                && let (Some(i), Want::Any) = (param, &wanted)
                && self.enum_operand_needs_expected(body, &arg.value)
            {
                deferred.push((i, &arg.value, arg_is_mut));
                continue;
            }
            // A tuple of float literals whose element types are not settled yet.
            if let (Some(i), Expr::Tuple { items, .. }, Want::Ty(t)) = (param, &arg.value, &wanted)
                && *t != Ty::Unknown
                && t.unknown()
                && !items.is_empty()
                && items.iter().all(float_written)
                && !needs_others
            {
                deferred.push((i, &arg.value, arg_is_mut));
                continue;
            }
            if let (Some(i), Expr::Lambda(l), Want::Ty(Ty::Fn(_))) = (param, &arg.value, &wanted) {
                lambdas.push((i, l));
            }
            // An `if` or a `match` given for a type parameter that another
            // argument settled to a whole number is checked by the range it
            // gives, as a name is, and widened to the settled range if it fits.
            // One whose every block is a literal takes it, as a literal does.
            let settled = param.is_some_and(|i| {
                matches!(signature.params[i].1, Ty::Param(p) if matches!(sol[p], Some(Ty::Int(_))))
            });
            let own = matches!(&arg.value, Expr::Match(m) if !literal_blocks(m));
            let wanted = if settled && !comparing && own {
                Want::Any
            } else {
                own_range(&arg.value, wanted, comparing)
            };
            // A compound proof parameter (tuple, enum, Never, proof function) is
            // checked with the call's value arguments substituted in, after the
            // value arguments are checked.
            if let Some(i) = param
                && !signature.proofs.get(i).copied().unwrap_or(false)
                && self.defs.is_proof_ty(&signature.params[i].1)
            {
                self.types
                    .insert(addr(&arg.value), signature.params[i].1.clone());
                continue;
            }
            let mark = body.extra.len();
            let kept_arg = param
                .is_some_and(|i| signature.keeps_param(i) && matches!(arg.value, Expr::Lambda(_)));
            let saved_listed = if kept_arg {
                let fn_fx = param
                    .and_then(|i| signature.fn_effects.get(i))
                    .cloned()
                    .unwrap_or_default();
                body.kept += 1;
                Some(std::mem::replace(&mut body.listed, fn_fx))
            } else {
                body.extra
                    .extend(self.lambda_effects(signature, param, &arg.value));
                None
            };
            let defs = self.defs;
            let written = param.and_then(|i| signature.written.get(i).cloned().flatten());
            let here = param.map_or(Ty::Unknown, |i| signature.params[i].1.clone());
            // For a tuple argument containing float literals passed to a trait
            // call whose parameter type is not yet settled, collect candidate
            // tuple types from matching `impl`s (such as `Convert[(Vec2, f32, f32), Vec4]`).
            let saved_tuple_cands =
                if let (Some(i), Expr::Tuple { items, .. }, Some((k, call_want))) =
                    (param, &arg.value, via)
                    && (matches!(wanted, Want::Any)
                        || matches!(&wanted, Want::Ty(t) if t.unknown()))
                    && items.iter().any(float_written)
                {
                    let cands: Vec<Vec<Ty>> = self
                        .trait_arg_candidates(
                            body,
                            k,
                            signature,
                            &sol,
                            call_want,
                            &signature.params[i].1,
                        )
                        .into_iter()
                        .filter_map(|ty| match ty {
                            Ty::Tuple(ts) if ts.len() == items.len() => Some(ts),
                            _ => None,
                        })
                        .collect();
                    if !cands.is_empty() {
                        Some(self.tuple_candidates.replace(cands))
                    } else {
                        None
                    }
                } else {
                    None
                };
            let gives = if let (Some(i), Expr::Lambda(l)) = (param, &arg.value)
                && matches!(wanted, Want::Any | Want::Ty(Ty::Param(_)))
                && matches!(signature.params[i].1, Ty::Param(_))
                && defs.env_of(l).is_some()
                && !leaves_a_type_out(l)
                && !l.params.is_empty()
            {
                let ty = self.held_lambda(body, l, "passed for a type parameter", true);
                self.types.insert(addr(&arg.value), ty.clone());
                ty
            } else {
                defs.writing(&here, written.clone(), || {
                    self.expr(body, &arg.value, &wanted)
                })
            };
            if let Some(prev) = saved_tuple_cands {
                self.tuple_candidates = prev;
            }
            if let Some(listed) = saved_listed {
                body.listed = listed;
                body.kept -= 1;
            }
            body.extra.truncate(mark);
            match param {
                Some(i) => {
                    let pattern = &signature.params[i].1;
                    // `Never` (an enum with no case) is accepted wherever any
                    // statement is owed.
                    if matches!(wanted, Want::Proof)
                        && matches!(&gives, Ty::Enum(e, _) if defs.file.enums[*e].cases.is_empty())
                    {
                        continue;
                    }
                    if !arg_is_mut && matches!(pattern, Ty::Param(_)) {
                        matched_int_params.push((i, &arg.value));
                    }
                    let widened_generic = if !comparing
                        && !arg_is_mut
                        && let (Ty::Int(g), Ty::Param(p)) = (&gives, pattern)
                        && let Some(Ty::Int(x)) = sol.get(*p).and_then(|t| t.as_ref())
                        && *g != *x
                    {
                        if x.holds(*g) {
                            self.widened.insert(addr(&arg.value), *x);
                            true
                        } else if g.holds(*x) && can_widen_param[*p] {
                            sol[*p] = Some(Ty::Int(*g));
                            true
                        } else {
                            false
                        }
                    } else {
                        false
                    };
                    if !widened_generic {
                        self.comparing = comparing;
                        defs.writing(&here, written, || {
                            self.fit(body, &arg.value, &gives, pattern, &mut sol, vars)
                        });
                        self.comparing = false;
                    }
                }
                None if gives == Ty::Nothing => {
                    self.errors.push(self.nothing_where(&arg.value, "text"));
                }
                None => {}
            }
        }
        // A literal takes the type the other arguments settle. When they do
        // not, only the first of them is reported.
        let mut reported = false;
        let ordered: Vec<_> = if deferred.len() <= 1 {
            deferred
        } else {
            let mut independent_calls = Vec::new();
            let mut dependent_calls = Vec::new();
            let mut enum_cases = Vec::new();
            let mut numbers = Vec::new();
            for item in deferred {
                match item.1 {
                    Expr::Case { .. } => enum_cases.push(item),
                    Expr::Field { .. }
                        if comparing && self.enum_operand_needs_expected(body, item.1) =>
                    {
                        enum_cases.push(item);
                    }
                    Expr::Call(inner)
                        if self.call_needs_expected(body, inner)
                            || (comparing && self.enum_operand_needs_expected(body, item.1)) =>
                    {
                        dependent_calls.push(item);
                    }
                    Expr::Call(_) => independent_calls.push(item),
                    _ => numbers.push(item),
                }
            }
            independent_calls
                .into_iter()
                .chain(numbers)
                .chain(dependent_calls)
                .chain(enum_cases)
                .collect()
        };
        for (i, value, arg_is_mut) in ordered {
            let pattern = &signature.params[i].1;
            let wanted = match pattern.partial(&sol) {
                // A list written out for a parameter that nothing else settles
                // has no type to be taken as, except in a comparison where both
                // sides are list literals (e.g. `[1, 2] == [1, 2]`), which fall
                // back to fixed-size array inference.
                t if t.unknown() && matches!(value, Expr::List { .. }) => {
                    if comparing {
                        if self.errors.len() > errors_before {
                            Want::Ty(Ty::Unknown)
                        } else {
                            Want::Any
                        }
                    } else {
                        if !reported {
                            reported = true;
                            self.errors.push(
                                Error::new(
                                    value.pos(),
                                    "a list is written where a list of a known type is needed",
                                )
                                .with_fix("write its type, as in `xs: List[Nat] = [1, 2, 3]`"),
                            );
                        }
                        Want::Ty(Ty::Unknown)
                    }
                }
                // A tuple of float literals whose parameter type is still
                // partially unknown: pass what is known so `tuple_expr` uses
                // it and defaults the rest.
                t if t.unknown() && matches!(value, Expr::Tuple { .. }) => Want::Ty(t),
                // A whole number that fits an `i64` is one when nothing
                // decides, with no mistake to report, so it is given its type.
                t if t.unknown() && !pattern.partial(&from_place).unknown() => {
                    Want::Ty(pattern.partial(&from_place))
                }
                t if t.unknown() && float_written(value) => {
                    let from_trait = via.and_then(|(k, call_want)| {
                        let floats: Vec<Float> = self
                            .trait_arg_candidates(body, k, signature, &sol, call_want, pattern)
                            .into_iter()
                            .filter_map(|ty| match ty {
                                Ty::Float(f) => Some(f),
                                _ => None,
                            })
                            .collect();
                        let first = *floats.first()?;
                        floats
                            .iter()
                            .all(|&f| f == first)
                            .then_some(Ty::Float(first))
                    });
                    from_trait.map_or(Want::Any, Want::Ty)
                }
                t if t.unknown() && matches!(value, Expr::Call(_)) => {
                    if self.errors.len() > errors_before {
                        Want::Ty(Ty::Unknown)
                    } else if comparing
                        && i < 2
                        && sol.len() >= 2
                        && let Some(other) = sol.get(1 - i).and_then(|t| t.as_ref())
                        && !other.unknown()
                    {
                        Want::Ty(other.clone())
                    } else {
                        Want::Any
                    }
                }
                t if t.unknown()
                    && (fits_i64(value)
                        || matches!(value, Expr::Match(m) if literal_blocks(m))) =>
                {
                    Want::Any
                }
                t if t.unknown() && reported => Want::Ty(Ty::Unknown),
                t if t.unknown() => {
                    reported = true;
                    Want::Any
                }
                t => Want::Ty(t),
            };
            let defs = self.defs;
            let written = signature.written.get(i).cloned().flatten();
            let here = signature.params[i].1.clone();
            let wanted = own_range(value, wanted, comparing);
            let gives = defs.writing(&here, written.clone(), || self.expr(body, value, &wanted));
            if !arg_is_mut && matches!(pattern, Ty::Param(_)) {
                matched_int_params.push((i, value));
            }
            let widened_generic = if !comparing
                && !arg_is_mut
                && let (Ty::Int(g), Ty::Param(p)) = (&gives, pattern)
                && let Some(Ty::Int(x)) = sol.get(*p).and_then(|t| t.as_ref())
                && *g != *x
            {
                if x.holds(*g) {
                    self.widened.insert(addr(value), *x);
                    true
                } else if g.holds(*x) && can_widen_param[*p] {
                    sol[*p] = Some(Ty::Int(*g));
                    true
                } else {
                    false
                }
            } else {
                false
            };
            if !widened_generic {
                self.comparing = comparing;
                defs.writing(&here, written, || {
                    self.fit(body, value, &gives, pattern, &mut sol, vars)
                });
                self.comparing = false;
            }
        }
        // Record widening for any earlier non-`mut` generic integer argument
        // whose type parameter was widened by a later argument.
        if !comparing {
            for (i, value) in matched_int_params {
                if let Ty::Param(p) = &signature.params[i].1
                    && let Some(Ty::Int(wide)) = sol.get(*p).and_then(|t| t.as_ref())
                    && let Some(Ty::Int(from)) = self.types.get(&addr(value))
                    && *from != *wide
                    && wide.holds(*from)
                {
                    self.widened.insert(addr(value), *wide);
                }
            }
        }
        // The two sides of a comparison that are two ranges are taken as the
        // smallest range that holds both.
        if comparing
            && let [Ty::Int(a), Ty::Int(b)] = call
                .args
                .iter()
                .map(|a| {
                    self.types
                        .get(&addr(&a.value))
                        .cloned()
                        .unwrap_or(Ty::Unknown)
                })
                .collect::<Vec<_>>()[..]
            && a != b
            && let Some(h) = a.hull(b)
        {
            for (arg, int) in call.args.iter().zip([a, b]) {
                if int != h {
                    self.widened.insert(addr(&arg.value), h);
                }
            }
        }
        // A lambda whose parameters' types nothing decided, and which writes
        // none of them.
        if self.errors.len() == errors_before
            && let Some(l) = lambdas.iter().find_map(|&(i, l)| {
                let Ty::Fn(items) = signature.params[i].1.partial(&sol) else {
                    return None;
                };
                (l.types.iter().zip(&items))
                    .any(|(t, w)| t.is_none() && *w == Ty::Unknown)
                    .then_some(l)
            })
        {
            self.errors.push(
                Error::new(
                    l.pos,
                    "nothing decides the types of this lambda's parameters, so it writes them",
                )
                .with_fix("write each type, as in `fn(v: T) { ... }`"),
            );
        }
        let missing: Vec<String> = (signature.params.iter().enumerate())
            .zip(given.iter().zip(&signature.defaults))
            .filter(|(_, (given, default))| !**given && !**default)
            .filter(|((_, (p, _)), _)| !(unknown && p.contains('@')))
            .map(|((i, (p, _)), _)| param_words(p, i))
            .collect();
        let all_by_name = !missing.is_empty()
            && signature
                .named_from
                .is_some_and(|k| (0..k).all(|i| given[i] || signature.defaults[i]));
        if is_print && !missing.is_empty() {
            self.errors.push(
                Error::new(call.end, "`print` needs the text to write")
                    .with_fix("write `print(\"hello\")`"),
            );
        } else if all_by_name {
            self.errors.push(Error::new(
                call.end,
                format!("`{}` needs {}", call.callee, sentence(missing)),
            ));
        } else if !missing.is_empty() {
            self.errors.push(Error::new(
                call.end,
                format!(
                    "`{}` needs an argument for {}",
                    call.callee,
                    sentence(missing)
                ),
            ));
        }
        sol
    }

    /// Checks a circle of functions that call each other, which the call at
    /// `pos` from `f` to `callee` closes among the functions being walked: each has a
    /// `decreases` of as many parts as the others, each call between two of
    /// them was proven smaller by the measure the callee states, and when one
    /// of the calls is not the last thing a function does, each carries `alloc`,
    /// as the frames are kept in its memory.
    fn circle(&mut self, f: usize, callee: usize, pos: Pos) {
        let defs = self.defs;
        let at = self.walking.iter().position(|&m| m == callee);
        let Some(at) = at else { return };
        let mut members: Vec<usize> = self.walking[at..].to_vec();
        members.push(f);
        let calls: Vec<Pos> = self.walked_calls[at..]
            .iter()
            .copied()
            .chain([pos])
            .collect();
        let mut sorted = members.clone();
        sorted.sort_unstable();
        if self.circles.contains(&sorted) {
            return;
        }
        self.circles.push(sorted);
        let name = |m: usize| format!("`{}`", defs.file.functions[m].name);
        let names = listed(&members.iter().map(|&m| name(m)).collect::<Vec<_>>());
        let without: Vec<String> = (members.iter())
            .filter(|&&m| defs.file.functions[m].decreases.is_empty())
            .map(|&m| name(m))
            .collect();
        let structural = !without.is_empty() && self.structural(f, &calls);
        if !without.is_empty() && !structural {
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "{names} call each other, and a function in a circle of functions needs a `decreases`, which {} {}",
                        listed(&without),
                        if without.len() == 1 { "has not" } else { "have none" }
                    ),
                )
                .with_fix(
                    "write `decreases` after the signature, with a whole number that is smaller at each call, and as many parts as the other functions of the circle have",
                ),
            );
            return;
        }
        let parts = defs.file.functions[members[0]].decreases.len();
        if !structural
            && members
                .iter()
                .any(|&m| defs.file.functions[m].decreases.len() != parts)
        {
            let counts = (members.iter())
                .map(|&m| format!("{} has {}", name(m), defs.file.functions[m].decreases.len()))
                .collect::<Vec<_>>()
                .join(", ");
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "{names} call each other, and the `decreases` of each must have the same number of parts: {counts}"
                    ),
                )
                .with_fix("give each function of the circle a measure of the same number of parts"),
            );
            return;
        }
        for k in (0..members.len()).filter(|_| !structural) {
            let (from, to) = (members[k], members[(k + 1) % members.len()]);
            let found: Vec<Error> = (self.cross.iter())
                .filter(|(a, b, _)| (*a, *b) == (from, to))
                .map(|(_, _, e)| e.clone())
                .collect();
            self.errors.extend(found);
        }
        let keeps_a_frame = members
            .iter()
            .zip(&calls)
            .any(|(&m, call)| !tail_positions(&defs.file.functions[m]).contains(call));
        if keeps_a_frame {
            for &m in &members {
                let f = &defs.file.functions[m];
                if !defs.signatures[m].effects.iter().any(Effect::is_alloc) {
                    self.errors.push(
                        Error::new(
                            f.pos,
                            format!(
                                "{} is in a circle of functions that call each other, which keeps a frame at a call that is not the last thing a function does, so it needs the `Alloc` effect, which `{}` does not declare",
                                name(m),
                                f.name
                            ),
                        )
                        .with_fix(format!("add `Alloc` to the effects of `{}`", f.name)),
                    );
                }
            }
        }
    }

    /// Reports each call that closes a cycle of calls between functions
    /// written on their own, in a walk of the calls from `f`. `path` is the
    /// functions being walked, and `done` those already walked.
    ///
    /// The calls in a default that a call leaves out are calls of the
    /// function the call is written in, as the default is filled in there.
    pub(super) fn recursion(&mut self, f: usize, path: &mut Set<Item>, done: &mut Set<Item>) {
        path.insert(Item::Fn(f));
        let defs = self.defs;
        let mut all = Vec::new();
        let mut cycles = Vec::new();
        // The functions passed as values, which may be called.
        let mut passed = Vec::new();
        for e in exprs(values(&defs.file.functions[f].body)) {
            if let Some(&g) = self.fn_values.get(&addr(e)) {
                passed.push((e.pos(), g));
            }
            let Expr::Call(call) = e else {
                continue;
            };
            if self.value_calls.contains(&addr(call))
                || self.call_trait_calls.contains_key(&addr(call))
            {
                continue;
            }
            all.push(call);
            defs.defaults_called(call, &mut Vec::new(), &mut all, &mut cycles);
        }
        self.errors.extend(cycles.into_iter().map(default_cycle));
        let called = (all.into_iter())
            .filter(|call| call.qualifier.is_none())
            .filter_map(|call| {
                let callee = self.defs.function(call.name_pos, call.callee.as_str())?;
                Some((call.pos, callee))
            });
        let reached: Vec<(Pos, usize)> = called.chain(passed).collect();
        let own = &defs.file.functions[f];
        for (pos, callee) in reached {
            if callee == f {
                // A call of the function from itself ends only by the measure
                // of its `decreases`, which `call_decreases` proves smaller
                // where the call is checked.
                if own.decreases.is_empty() && !self.structural(f, &[pos]) {
                    self.errors.push(
                        Error::new(
                            pos,
                            format!(
                                "`{}` calls itself, and a function that calls itself needs a `decreases`",
                                own.name
                            ),
                        )
                        .with_fix(
                            "write `decreases` after the signature, with a whole number that is smaller at each call",
                        ),
                    );
                }
            } else if path.contains(&Item::Fn(callee)) {
                self.circle(f, callee, pos);
            } else if !done.contains(&Item::Fn(callee)) {
                self.walking.push(f);
                self.walked_calls.push(pos);
                self.recursion(callee, path, done);
                self.walked_calls.pop();
                self.walking.pop();
            }
        }
        path.remove(&Item::Fn(f));
        done.insert(Item::Fn(f));
    }
}

/// Where the calls are in the body of `f` that are the last thing it does: the
/// call it ends with, the calls the blocks of its last `if` or `match` end
/// with, and the call a `return` gives.
pub(super) fn tail_positions(f: &Function) -> Vec<Pos> {
    let mut out = Vec::new();
    tail_calls(&f.body, &mut out);
    for e in exprs(values(&f.body)) {
        if let Expr::Return { value: Some(v), .. } = e
            && let Expr::Call(c) = &**v
        {
            out.push(c.pos);
        }
    }
    out
}

/// Where the calls are that a block ends with, which are the last thing a
/// function does when the block is its body: the call it ends with, or the
/// calls the blocks of its last `if` or `match` end with, and the call a
/// `return` gives.
fn tail_calls(stmts: &[Stmt], out: &mut Vec<Pos>) {
    match stmts.last() {
        Some(Stmt::Expr(Expr::Match(m))) if matches!(m.form, Form::If { .. } | Form::Match) => {
            for arm in &m.arms {
                tail_calls(&arm.body, out);
            }
        }
        Some(Stmt::Expr(Expr::Call(c))) => out.push(c.pos),
        _ => {}
    }
}

/// Names written as a sentence says them: `a`, `a` and `b`, or `a`, `b`, and `c`.
fn listed(names: &[String]) -> String {
    match names {
        [] => String::new(),
        [one] => one.clone(),
        [a, b] => format!("{a} and {b}"),
        [rest @ .., last] => format!("{}, and {last}", rest.join(", ")),
    }
}

/// The type with each argument of an enum that is not known made `()`.
fn filled(ty: &Ty) -> Ty {
    match ty {
        Ty::Unknown => Ty::Nothing,
        Ty::Enum(e, args) => Ty::Enum(*e, args.iter().map(filled).collect()),
        other => other.clone(),
    }
}

/// What a field that holds a function is, where a call is written on it.
enum Held {
    /// The function, which is known.
    Named(usize),
    /// The types of the parameters and the result of a function that is not
    /// known yet, since the type parameter that stands for it is not settled.
    Items(Vec<Ty>),
}

impl<'a> Checker<'a> {
    /// What an argument is written as: a block as the source has it, and any
    /// other expression as `written_expr` says.
    fn argument_text(&self, arg: &Arg) -> String {
        let text = match &arg.value {
            Expr::Lambda(l) => self
                .source_between(l.pos, l.end)
                .unwrap_or_else(|| "{ ... }".to_string()),
            value if arg.mutable.is_some() => format!("mut {}", written_expr(value)),
            value if arg.take.is_some() => format!("take {}", written_expr(value)),
            value => written_expr(value),
        };
        if arg.spread.is_some() {
            format!("..{text}")
        } else {
            text
        }
    }

    /// The source from `from` through the character at `to`, for a place in the
    /// file that is built.
    fn source_between(&self, from: Pos, to: Pos) -> Option<String> {
        if from.line >= STEP || to.line >= STEP {
            return None;
        }
        let text = self.defs.file.text.as_ref()?;
        let lines: Vec<&str> = text.split('\n').collect();
        let mut out = String::new();
        for line in from.line..=to.line {
            let chars = lines.get(line - 1)?.chars();
            let skip = if line == from.line { from.col - 1 } else { 0 };
            let take = if line == to.line {
                to.col - skip.min(to.col)
            } else {
                usize::MAX
            };
            let part: String = chars.skip(skip).take(take).collect();
            // A block on several lines is advised on one, as a line break is no
            // part of a text.
            if line > from.line {
                out.push(' ');
            }
            out.push_str(if line > from.line {
                part.trim_start()
            } else {
                &part
            });
        }
        Some(out)
    }

    /// The call as it is written, each argument as it is, with those that the
    /// closure gives a name for written with it, and a block after the call
    /// after it.
    pub(super) fn call_written(
        &self,
        call: &Call,
        name_of: &dyn Fn(usize, &Arg) -> Option<String>,
    ) -> String {
        let mut args = Vec::new();
        let mut after = String::new();
        for (i, arg) in call.args.iter().enumerate() {
            if arg.after {
                after = format!(" {}", self.argument_text(arg));
                continue;
            }
            let text = self.argument_text(arg);
            args.push(match name_of(i, arg) {
                Some(name) => format!("{name}: {text}"),
                None => text,
            });
        }
        let head = if let Some(through) = &call.through {
            written_expr(through)
        } else if call.qualifier.is_none() && call.callee.contains('@') {
            self.defs
                .file
                .qualified
                .iter()
                .find(|q| q.name.1 == call.name_pos)
                .map(|q| format!("{}.{}", q.written.0, q.name.0))
                .unwrap_or_else(|| written_name(&call.callee).to_string())
        } else {
            let qualifier = call
                .qualifier
                .as_ref()
                .map_or(String::new(), |(q, _)| format!("{q}."));
            format!("{qualifier}{}", written_name(&call.callee))
        };
        let parentheses = if args.is_empty() && !after.is_empty() {
            String::new()
        } else {
            format!("({})", args.join(", "))
        };
        format!("{head}{parentheses}{after}")
    }

    /// The call with each argument by position that is for a parameter after
    /// the `;` written with that parameter's name.
    fn call_by_name(&self, call: &Call, signature: &Signature, positional: usize) -> String {
        let first = signature.named_from.unwrap_or(signature.params.len());
        let mut place = 0;
        let mut names: HashMap<usize, String> = HashMap::new();
        for (i, arg) in call.args.iter().enumerate() {
            if arg.name.is_none() && !arg.after {
                if place >= positional
                    && let Some((name, _)) = signature.params.get(first + place - positional)
                {
                    names.insert(i, name.clone());
                }
                place += 1;
            }
        }
        self.call_written(call, &|i, arg| {
            names
                .get(&i)
                .cloned()
                .or_else(|| arg.name.as_ref().map(|(n, _)| n.clone()))
        })
    }
}

/// Whether widening `from` to `to` changes the byte layout of values held in
/// memory behind a pointer (`List`, `Slice`, or a boxed recursive `struct` or
/// `enum`).
pub(super) fn list_stride_changes(defs: &Defs, from: &Ty, to: &Ty) -> bool {
    fn bits_differ(a: &Ty, b: &Ty) -> bool {
        match (a, b) {
            (Ty::Int(x), Ty::Int(y)) => x.bits() != y.bits(),
            (Ty::Struct(s, x), Ty::Struct(t, y)) | (Ty::Enum(s, x), Ty::Enum(t, y)) => {
                s == t && x.iter().zip(y).any(|(a, b)| bits_differ(a, b))
            }
            (Ty::Tuple(x), Ty::Tuple(y))
            | (Ty::List(x), Ty::List(y))
            | (Ty::Slice(x), Ty::Slice(y)) => {
                x.len() == y.len() && x.iter().zip(y).any(|(a, b)| bits_differ(a, b))
            }
            (Ty::Array(x, n), Ty::Array(y, m)) => n == m && bits_differ(&x[0], &y[0]),
            _ => false,
        }
    }
    match (from, to) {
        (Ty::List(a), Ty::List(b)) | (Ty::Slice(a), Ty::Slice(b)) => bits_differ(&a[0], &b[0]),
        (Ty::Struct(s, a), Ty::Struct(t, b)) if s == t => {
            if defs.boxed[*s] {
                a.iter().zip(b).any(|(x, y)| bits_differ(x, y))
            } else {
                a.iter()
                    .zip(b)
                    .any(|(x, y)| list_stride_changes(defs, x, y))
            }
        }
        (Ty::Enum(e, a), Ty::Enum(t, b)) if e == t => {
            if defs.boxed_enums[*e] {
                a.iter().zip(b).any(|(x, y)| bits_differ(x, y))
            } else {
                a.iter()
                    .zip(b)
                    .any(|(x, y)| list_stride_changes(defs, x, y))
            }
        }
        (Ty::Tuple(a), Ty::Tuple(b)) => {
            a.len() == b.len()
                && a.iter()
                    .zip(b)
                    .any(|(x, y)| list_stride_changes(defs, x, y))
        }
        (Ty::Array(a, n), Ty::Array(b, m)) => n == m && list_stride_changes(defs, &a[0], &b[0]),
        (Ty::DynArray(a, da), Ty::DynArray(b, db)) => da == db && bits_differ(&a[0], &b[0]),
        _ => false,
    }
}

fn ty_has_dyn_array(ty: &Ty) -> bool {
    matches!(ty, Ty::DynArray(..)) || ty.args().iter().any(ty_has_dyn_array)
}

fn sig_has_dyn_array(sig: &Signature) -> bool {
    ty_has_dyn_array(&sig.gives) || sig.params.iter().any(|(_, t)| ty_has_dyn_array(t))
}

impl<'a> Checker<'a> {
    /// Builds a mapping from a callee's `Nat`/`Pos` parameter names to the
    /// caller's immutable binding names or compile-time constants so that
    /// `Ty::DynArray` parameter and return types are checked in the caller's
    /// scope. Any callee dimension parameter that cannot be validly
    /// substituted (e.g. passed a `mut` variable or a non-constant runtime
    /// expression) is reported and returned in the second vector so it is
    /// scrubbed before checking/returning the signature.
    fn call_dim_subst(
        &mut self,
        body: &Body<'a>,
        call: &Call,
        sig: &Signature,
    ) -> (Vec<(String, DynDim)>, Vec<String>) {
        let mut needed_dims = Vec::new();
        for (_, pt) in &sig.params {
            pt.collect_dyn_vars(&mut needed_dims);
        }
        sig.gives.collect_dyn_vars(&mut needed_dims);

        let mut out = Vec::new();
        let mut bad = Vec::new();
        let by_position = sig.by_position();
        for (idx, arg) in call.args.iter().enumerate() {
            let param_idx = match &arg.name {
                Some((name, _)) => sig.params.iter().position(|(p, _)| p == name),
                None if idx < by_position => Some(idx),
                None => None,
            };
            let Some(pi) = param_idx else {
                continue;
            };
            let (p_name, p_ty) = &sig.params[pi];
            if !matches!(p_ty, Ty::Int(_)) {
                continue;
            }
            let is_dim_param = needed_dims.iter().any(|d| d == p_name);
            if let Some((root, path)) = expr_dyn_path(&arg.value) {
                if body.vars.iter().any(|v| v == root) {
                    if is_dim_param {
                        self.errors.push(
                            Error::new(
                                arg.value.pos(),
                                format!(
                                    "`{root}` is `mut`, so it cannot be passed as array dimension `{p_name}`"
                                ),
                            )
                            .with_fix(
                                "bind it to an immutable `Nat` name first, or pass an immutable binding",
                            ),
                        );
                        bad.push(p_name.clone());
                    }
                } else if let Some(Ty::Int(int)) = dyn_dim_ty(self.defs, &body.names, &path) {
                    if int.min() == int.max() && int.min() >= 0 {
                        out.push((p_name.clone(), DynDim::Const(int.min() as u64)));
                    } else {
                        out.push((p_name.clone(), DynDim::Var(path)));
                    }
                } else if is_dim_param {
                    bad.push(p_name.clone());
                }
            } else if let Some(v) = for_arrays::eval_const_nat(
                &arg.value,
                &|e| match e {
                    Expr::Name { name, .. } => body
                        .names
                        .iter()
                        .rfind(|(n, _)| n == name)
                        .map(|(_, t)| t.clone()),
                    _ => None,
                },
                &|n| body.lookup_const_int(n),
            ) && v >= 0
                && let Ok(u) = u64::try_from(v)
            {
                out.push((p_name.clone(), DynDim::Const(u)));
            } else if is_dim_param {
                self.errors.push(
                    Error::new(
                        arg.value.pos(),
                        format!(
                            "array dimension `{p_name}` must be an immutable `Nat` binding or a compile-time constant"
                        ),
                    )
                    .with_fix("bind the size to an immutable `Nat` name before passing it"),
                );
                bad.push(p_name.clone());
            }
        }
        for d in needed_dims {
            if !out.iter().any(|(p, _)| p == &d) && !bad.iter().any(|b| b == &d) {
                bad.push(d);
            }
        }
        (out, bad)
    }
}
