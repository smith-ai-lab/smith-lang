//! Checks effects: the effects a function lists and those a call or a name
//! needs, and what a default may carry.

use super::*;
use crate::parser::{EffectDef, is_operation};

/// The effects the standard library declares, other than `console`.
pub(super) const LIBRARY_EFFECTS: &[&str] = &["fs", "net", "task", "time", "ui"];

/// The effects the compiler builds.
pub(super) const BUILT: &[&str] = &["console", "alloc", "diverge"];

/// The effects built into the compiler.
pub(super) const BUILT_IN_EFFECTS: &[&str] = &["alloc", "gpu", "diverge", "foreign", "exec"];

/// An operation of an effect that the target answers when the effect reaches
/// `main` with no handler: the effect and the operation as the library's
/// source declares them.
pub(super) struct Provided {
    pub(super) effect: &'static str,
    pub(super) operation: &'static str,
    /// The function of the same module, written in Smith, that answers the
    /// operation by asking the kernel, when the target does not build the
    /// operation itself. The target gives it plain numbers, and it builds the
    /// `Result` or the handle that the operation gives from them.
    pub(super) through: Option<&'static str>,
}

/// The operations the target provides, which a handler will replace.
pub(super) const PROVIDED: &[Provided] = &[
    Provided {
        effect: "console",
        operation: "print",
        through: None,
    },
    Provided {
        effect: "console",
        operation: "input",
        through: None,
    },
    Provided {
        effect: "entropy",
        operation: "fill",
        through: None,
    },
    Provided {
        effect: "fs",
        operation: "open_file",
        through: Some("system_open_file"),
    },
    Provided {
        effect: "fs",
        operation: "create_file",
        through: Some("system_create_file"),
    },
    Provided {
        effect: "fs",
        operation: "close_read",
        through: Some("system_close_read"),
    },
    Provided {
        effect: "fs",
        operation: "close_write",
        through: Some("system_close_write"),
    },
    Provided {
        effect: "fs",
        operation: "size",
        through: Some("system_size"),
    },
    Provided {
        effect: "fs",
        operation: "read",
        through: Some("system_read"),
    },
    Provided {
        effect: "fs",
        operation: "write",
        through: Some("system_write"),
    },
    Provided {
        effect: "net",
        operation: "listen_on",
        through: Some("system_listen_on"),
    },
    Provided {
        effect: "net",
        operation: "accept",
        through: Some("system_accept"),
    },
    Provided {
        effect: "net",
        operation: "stop",
        through: Some("system_stop"),
    },
    Provided {
        effect: "net",
        operation: "connect_to",
        through: Some("system_connect_to"),
    },
    Provided {
        effect: "net",
        operation: "read",
        through: Some("system_read"),
    },
    Provided {
        effect: "net",
        operation: "write",
        through: Some("system_write"),
    },
    Provided {
        effect: "net",
        operation: "close",
        through: Some("system_close"),
    },
    Provided {
        effect: "net",
        operation: "bind_to",
        through: Some("system_bind_to"),
    },
    Provided {
        effect: "net",
        operation: "send",
        through: Some("system_send"),
    },
    Provided {
        effect: "net",
        operation: "receive",
        through: Some("system_receive"),
    },
    Provided {
        effect: "net",
        operation: "unbind",
        through: Some("system_unbind"),
    },
    Provided {
        effect: "task",
        operation: "start",
        through: Some("system_start"),
    },
    Provided {
        effect: "task",
        operation: "finish",
        through: Some("system_finish"),
    },
    Provided {
        effect: "task",
        operation: "quiet",
        through: Some("system_quiet"),
    },
    Provided {
        effect: "task",
        operation: "timed_out",
        through: Some("system_timed_out"),
    },
    Provided {
        effect: "task",
        operation: "limit",
        through: Some("system_limit"),
    },
    Provided {
        effect: "time",
        operation: "now",
        through: Some("system_now"),
    },
    Provided {
        effect: "time",
        operation: "sleep",
        through: Some("system_sleep"),
    },
];

/// What the target provides for a function, when it is the operation of an
/// effect of the library that the target provides.
pub(super) fn provided_by(f: &crate::parser::Function) -> Option<&'static Provided> {
    if !is_operation(f) || !of_std(f.pos) {
        return None;
    }
    let effect = written_name(&f.effects.first()?.0);
    PROVIDED
        .iter()
        .find(|p| p.effect == effect && p.operation == written_name(&f.name))
}

/// A name as the program writes it: without the module that a name which is
/// not listed is written with after it.
pub(super) fn written_name(name: &str) -> &str {
    name.split('@').next().unwrap_or(name)
}

/// Whether a call is of `alloc`, the effect the compiler builds, which no file
/// declares, so that its handler has the body to run and no operation.
pub(super) fn is_arena_call(defs: &Defs, call: &Call) -> bool {
    written_name(&call.callee) == "alloc"
        && defs.effect_named(&call.callee).is_none()
        && defs.function(call.name_pos, &call.callee).is_none()
}

/// The signature of a call of `alloc`: the body to run, which may carry
/// `alloc`, and gives what the call gives.
pub(super) fn arena_signature() -> Signature {
    Signature {
        written: Vec::new(),
        scope: Scope {
            names: vec!["T".to_string()],
            invalid: vec![false],
            copy: vec![false],
            discard: vec![false],
            ..Scope::default()
        },
        defaults: vec![false],
        params: vec![("body".to_string(), Ty::Fn(vec![Ty::Param(0)]))],
        param_defaults: vec![None],
        named_from: None,
        gives: Ty::Param(0),
        gives_param: None,
        gives_held: Vec::new(),
        effects: Vec::new(),
        fn_effects: vec![vec!["alloc".to_string()]],
    }
}

impl<'a> Defs<'a> {
    /// Whether the file declares an effect with the name.
    pub(super) fn declares(&self, effect: &str) -> bool {
        self.file.effects.iter().any(|e| e.name == effect)
    }

    /// Whether the copy is of an operation of an effect.
    pub(super) fn is_operation_of(&self, instance: &Instance) -> bool {
        matches!(instance.template, Template::Free(f) if self.is_operation(f))
    }

    /// The effect an operation is of, by its place among the file's, and its
    /// place among the effect's operations.
    pub(super) fn operation_of(&self, f: usize) -> (usize, usize) {
        let f = &self.file.functions[f];
        let effect = self.effect_named(&f.effects[0].0).expect("declared");
        let at = (self.file.effects[effect].operations.iter())
            .position(|o| *o == f.name)
            .expect("listed");
        (effect, at)
    }

    /// Whether a function of the file is an operation of an effect.
    pub(super) fn is_operation(&self, f: usize) -> bool {
        is_operation(&self.file.functions[f])
    }

    /// Whether an effect is `task` of `std.task`, whose handlers are the
    /// schedulers, whose state goes through each poll.
    pub(super) fn is_scheduler(&self, effect: usize) -> bool {
        self.file
            .effects
            .get(effect)
            .is_some_and(|def| of_std(def.pos) && written_name(&def.name) == "task")
    }

    /// The place among the file's effects of the effect the name is the
    /// handler of, when it is the name of one.
    pub(super) fn effect_named(&self, name: &str) -> Option<usize> {
        self.file.effects.iter().position(|e| e.name == name)
    }

    /// The error for a handler written at `at`, of an effect that another
    /// module declares and has operations that it keeps private, if it is one.
    pub(super) fn private_operations(&self, effect: usize, at: Pos) -> Option<Error> {
        let def = &self.file.effects[effect];
        if !of_library(def.pos) || module_of(def.pos) == module_of(at) {
            return None;
        }
        let private: Vec<&str> = (def.operations.iter().zip(&def.public))
            .filter(|(_, public)| public.is_none())
            .map(|(name, _)| written_name(name))
            .collect();
        let first = private.first()?;
        let module = (self.file.modules.iter())
            .find(|(n, _)| *n == module_of(def.pos))
            .map_or("its module", |(_, name)| name.as_str());
        let file = match module.strip_prefix("std.") {
            Some(name) => format!("std/{name}.smith"),
            None => format!("{}.smith", module.replace('.', "/")),
        };
        let names: Vec<String> = private.iter().map(|n| format!("`{n}`")).collect();
        Some(
            Error::new(
                at,
                format!(
                    "`{}` has operations that are private to `{module}`, so it cannot be handled here: {}",
                    written_name(&def.name),
                    names.join(", ")
                ),
            )
            .with_fix(format!("write `pub` before `{first}` in `{file}`")),
        )
    }

    /// The first operation of an effect that has type parameters of its own,
    /// which a handler would have to check its lambda against as parameters
    /// distinct from its own.
    pub(super) fn generic_operation(&self, effect: usize) -> Option<&str> {
        let def = &self.file.effects[effect];
        def.operations.iter().find_map(|name| {
            let f = self.function(def.pos, name)?;
            (!self.signatures[f].scope.names.is_empty()).then(|| written_name(name))
        })
    }

    /// How many type parameters of their own the operations of an effect have
    /// before the `at`th, and how many they have in all, which place the
    /// parameters of each operation after the type parameters of the function a
    /// handler is written in.
    pub(crate) fn own_parameters(&self, effect: usize, at: usize) -> (usize, usize) {
        let def = &self.file.effects[effect];
        let count = |name: &String| {
            self.function(def.pos, name)
                .map_or(0, |f| self.signatures[f].scope.names.len())
        };
        let before = def.operations[..at].iter().map(count).sum();
        let all = def.operations.iter().map(count).sum();
        (before, all)
    }

    /// The type parameters the operations of an effect have of their own, one
    /// after another, for a handler written in a function that has `base` type
    /// parameters: their names, what each is known to have, and what their
    /// bounds require, among the type parameters of the function and these.
    pub(super) fn own_scope(&self, effect: usize, base: usize) -> Scope {
        let def = &self.file.effects[effect];
        let mut own = Scope::default();
        for name in &def.operations {
            let Some(f) = self.function(def.pos, name) else {
                continue;
            };
            let sig = &self.signatures[f];
            let by = base + own.names.len();
            own.names.extend(sig.scope.names.iter().cloned());
            own.invalid.extend(sig.scope.invalid.iter().copied());
            own.copy.extend(sig.scope.copy.iter().copied());
            own.discard.extend(sig.scope.discard.iter().copied());
            for r in &sig.scope.requires {
                own.requires.push(Requirement {
                    of: r.of,
                    types: r.types.iter().map(|t| t.shifted(by)).collect(),
                });
            }
        }
        own
    }

    /// The signature of a call of an effect's name, as `handler_signature`
    /// says, for a handler written in a function that has `base` type
    /// parameters. Each type parameter an operation has of its own is one more
    /// parameter after those, distinct from them and from the handler's own,
    /// which is the last. A lambda is checked against them as a generic
    /// function is, and they are fixed: the lambda cannot take any of them to
    /// be a type.
    pub(super) fn handler_signature_in(&self, effect: usize, base: usize) -> Signature {
        let def = &self.file.effects[effect];
        let mut params: Vec<(String, Ty)> = Vec::new();
        let mut taken = 0;
        for name in &def.operations {
            let f = self
                .function(def.pos, name)
                .expect("an operation is a function of the module that declares the effect");
            let sig = &self.signatures[f];
            let by = base + taken;
            let mut items: Vec<Ty> = sig.params.iter().map(|(_, t)| t.shifted(by)).collect();
            items.push(sig.gives.shifted(by));
            taken += sig.scope.names.len();
            params.push((written_name(name).to_string(), Ty::Fn(items)));
        }
        let own = base + taken;
        params.push(("body".to_string(), Ty::Fn(vec![Ty::Param(own)])));
        let mut fn_effects = vec![Vec::new(); params.len()];
        fn_effects[params.len() - 1] = vec![def.name.clone()];
        let count = own + 1;
        Signature {
            written: Vec::new(),
            scope: Scope {
                names: (0..count).map(|_| "T".to_string()).collect(),
                invalid: vec![false; count],
                copy: vec![false; count],
                discard: vec![false; count],
                ..Scope::default()
            },
            defaults: vec![false; params.len()],
            params,
            param_defaults: vec![None; count],
            named_from: None,
            gives: Ty::Param(own),
            gives_param: None,
            gives_held: Vec::new(),
            effects: Vec::new(),
            fn_effects,
        }
    }

    /// The signature of a call of an effect's name: a function for each
    /// operation, which takes all of the operation's parameters, and the body
    /// to run with them in force, which may carry the effect and gives what
    /// the call gives.
    pub(super) fn handler_signature(&self, effect: usize) -> Signature {
        let def = &self.file.effects[effect];
        let mut params: Vec<(String, Ty)> = Vec::new();
        for name in &def.operations {
            let f = self
                .function(def.pos, name)
                .expect("an operation is a function of the module that declares the effect");
            let sig = &self.signatures[f];
            let mut items: Vec<Ty> = sig.params.iter().map(|(_, t)| t.clone()).collect();
            items.push(sig.gives.clone());
            params.push((written_name(name).to_string(), Ty::Fn(items)));
        }
        params.push(("body".to_string(), Ty::Fn(vec![Ty::Param(0)])));
        let mut fn_effects = vec![Vec::new(); params.len()];
        fn_effects[params.len() - 1] = vec![def.name.clone()];
        Signature {
            written: Vec::new(),
            scope: Scope {
                names: vec!["T".to_string()],
                invalid: vec![false],
                copy: vec![false],
                discard: vec![false],
                ..Scope::default()
            },
            defaults: vec![false; params.len()],
            params,
            param_defaults: vec![None],
            named_from: None,
            gives: Ty::Param(0),
            gives_param: None,
            gives_held: Vec::new(),
            effects: Vec::new(),
            fn_effects,
        }
    }

    /// Whether an effect is one a handler answers: it is declared, and the
    /// target does not answer it.
    pub(super) fn handled(&self, effect: &str) -> bool {
        self.file
            .effects
            .iter()
            .any(|e| e.name == effect && !self.provided_effect(e))
    }

    /// Whether the target answers a declared effect: it is one of the
    /// library's that a row of the table answers.
    pub(super) fn provided_effect(&self, effect: &EffectDef) -> bool {
        answered(effect)
    }

    /// What the target provides for a function of the file, when it is the
    /// operation of an effect of the library that the target provides.
    pub(super) fn provided(&self, f: usize) -> Option<&'static Provided> {
        provided_by(&self.file.functions[f])
    }
}

/// Whether the target answers a declared effect: it is one of the library's
/// that a row of the table answers.
fn answered(effect: &EffectDef) -> bool {
    of_std(effect.pos)
        && PROVIDED
            .iter()
            .any(|p| p.effect == written_name(&effect.name))
}

/// The errors of the effects a file declares: an effect named twice, and the
/// effects `main` carries that nothing answers.
pub(super) fn declarations(file: &File, main: usize, errors: &mut Vec<Error>) {
    for (i, e) in file.effects.iter().enumerate() {
        if file.effects[..i].iter().any(|d| d.name == e.name) {
            errors.push(Error::new(
                e.pos,
                format!(
                    "there is already an effect named `{}`",
                    written_name(&e.name)
                ),
            ));
        }
    }
    for (effect, pos) in &file.functions[main].effects {
        let Some(declared) = file.effects.iter().find(|e| e.name == *effect) else {
            continue;
        };
        if !answered(declared) {
            errors.push(Error::new(
                *pos,
                format!(
                    "`main` carries the `{}` effect, which the target does not provide and no handler answers",
                    written_name(effect)
                ),
            ));
        }
    }
}

impl<'a> Checker<'a> {
    /// The effects a lambda given for the parameter `param` of a call may
    /// carry beside those of the function it is written in.
    pub(super) fn lambda_effects(
        &self,
        signature: &Signature,
        param: Option<usize>,
        value: &Expr,
    ) -> Vec<String> {
        match (param, value) {
            (Some(i), Expr::Lambda(_)) => signature.fn_effects.get(i).cloned().unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Checks the effects written on the function types of the parameters.
    pub(super) fn parameter_effects(&mut self, def: &Function) {
        for p in &def.params {
            self.effects(self.defs.file.listed(p.pos, &p.effects));
        }
    }

    /// Checks a call of the name of an effect, which handles it: the lambdas
    /// for the operations and the body, which gives what the call gives.
    pub(super) fn handler_call(&mut self, body: &mut Body<'a>, call: &Call, effect: usize) -> Ty {
        // A handler of `task` is written in `std/`: one that a program writes
        // could give `finish` a number that no `start` gave, drop a frame, or
        // give one child's frame for another's number.
        let def = &self.defs.file.effects[effect];
        if of_std(def.pos) && written_name(&def.name) == "task" && !of_std(call.pos) {
            self.errors.push(
                Error::new(
                    call.name_pos,
                    "`task` is handled only by the schedulers of `std.task`, since a handler that is not one of them could give a frame for the wrong number",
                )
                .with_fix("write `with tasks()`, which `std.task` has"),
            );
            self.refusals += 1;
            return self.unknown_call(body, call);
        }
        // A lambda for an operation that has type parameters of its own is
        // checked against them as a generic function is: they come after those
        // of the function the handler is written in, so that the three are
        // distinct, and they are fixed, so that the lambda is the same for every
        // type they stand for.
        let generic = self.defs.generic_operation(effect).is_some() && body.f.is_some();
        if self.defs.generic_operation(effect).is_some() && !generic {
            let operation = self.defs.generic_operation(effect).unwrap_or_default();
            self.errors.push(Error::unsupported(
                call.name_pos,
                &format!(
                    "a handler of `{operation}`, an operation with type parameters of its own, outside a function,"
                ),
            ));
            self.refusals += 1;
            return self.unknown_call(body, call);
        }
        let (signature, outer) = if generic {
            let function = addr(body.f.expect("a function"));
            // Each handler has places of its own among the type parameters, after
            // those of the function and of every handler before it.
            let key = addr(call);
            let running = self
                .extended
                .entry(function)
                .or_insert_with(|| body.scope.clone());
            let start = match self.handler_slots.get(&key) {
                Some(&start) => start,
                None => {
                    let start = running.names.len();
                    let mine = self.defs.own_scope(effect, start);
                    running.names.extend(mine.names);
                    running.invalid.extend(mine.invalid);
                    running.copy.extend(mine.copy);
                    running.discard.extend(mine.discard);
                    running.requires.extend(mine.requires);
                    self.handler_slots.insert(key, start);
                    start
                }
            };
            let extended: &'a Scope = Box::leak(Box::new(running.clone()));
            for arg in &call.args {
                if let Expr::Lambda(l) = &arg.value {
                    self.lambda_base.insert(addr(&**l), start);
                }
            }
            let signature = self.defs.handler_signature_in(effect, start);
            let own = signature.scope.names.len() - 1;
            let mut seeded: Vec<Option<Ty>> = (0..own).map(|i| Some(Ty::Param(i))).collect();
            seeded.push(None);
            self.seeded = Some(seeded);
            (
                signature,
                Some(std::mem::replace(&mut body.scope, extended)),
            )
        } else {
            (self.defs.handler_signature(effect), None)
        };
        let before = self.errors.len();
        let private = self.defs.private_operations(effect, call.name_pos);
        let sol = self.arguments(body, call, &signature, false, None, None);
        if let Some(outer) = outer {
            body.scope = outer;
        }
        // A handler names every operation, and one that is private to another
        // module cannot be named here. That is the one mistake of the call.
        if let Some(error) = private {
            self.errors.truncate(before);
            self.errors.push(error);
            self.refusals += 1;
        }
        signature.gives.solved(&sol)
    }

    /// Checks a call of `alloc`, which handles it with a fresh arena for the
    /// body.
    pub(super) fn arena_call(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        let signature = arena_signature();
        let sol = self.arguments(body, call, &signature, false, None, None);
        signature.gives.solved(&sol)
    }

    /// Refuses a child that assigns a `mut` of the function it is written in:
    /// a child reads a `mut` as it was at the spawn, and what it finds out
    /// comes back through `join`.
    pub(super) fn child_assigns(&mut self, body: &Body<'a>, call: &Call) {
        for arg in &call.args {
            let Expr::Lambda(l) = &arg.value else {
                continue;
            };
            for stmt in statements(&l.body) {
                let (Stmt::Assign { name, pos, .. }
                | Stmt::Define {
                    name,
                    pos,
                    var: false,
                    ..
                }) = stmt
                else {
                    continue;
                };
                if body.vars.iter().any(|v| v == name) {
                    self.errors.push(
                        Error::new(
                            *pos,
                            format!(
                                "this child assigns `{name}`, which belongs to the function it is spawned in, and a child reads a `mut` as it was at the spawn"
                            ),
                        )
                        .with_fix("give the new value back as the value of the child, and read it with `join`"),
                    );
                }
            }
        }
    }

    /// Checks a list of effects: each named once, each one there is.
    pub(super) fn effects(&mut self, effects: &[(String, Pos)]) {
        let mut listed: Vec<&str> = Vec::new();
        for (effect, pos) in effects {
            let effect = effect.as_str();
            if listed.contains(&effect) {
                let mut once: Vec<&str> = Vec::new();
                for (e, _) in effects {
                    if !once.contains(&e.as_str()) {
                        once.push(e);
                    }
                }
                self.errors.push(
                    Error::new(*pos, format!("the `{effect}` effect is already listed"))
                        .with_fix(format!("write `<{}>`", once.join(", "))),
                );
                continue;
            }
            listed.push(effect);
            if BUILT.contains(&effect) || self.defs.declares(effect) {
                continue;
            }
            if LIBRARY_EFFECTS.contains(&effect) || BUILT_IN_EFFECTS.contains(&effect) {
                self.errors
                    .push(Error::unsupported(*pos, &format!("the `{effect}` effect")));
            } else {
                self.errors.push(Error::new(
                    *pos,
                    format!("there is no effect named `{effect}`"),
                ));
            }
        }
    }

    /// Reports a call in a default of a function with this signature, if it
    /// carries an effect, and gives whether it does.
    pub(super) fn effect_in_default(
        &mut self,
        body: &Body,
        call: &Call,
        signature: &Signature,
    ) -> bool {
        // The default of a parameter that takes a function carries the effects
        // the type of the parameter lists, as the function calls it under them.
        let unlisted = (signature.effects.iter()).find(|e| !body.extra.contains(e));
        let (Some(_), Some(effect)) = (&body.default, unlisted) else {
            return false;
        };
        self.errors.push(Error::new(
            call.pos,
            format!(
                "a default carries no effect, and `{}` needs the `{effect}` effect",
                call.callee
            ),
        ));
        true
    }

    /// Reports that what is at `pos`, which an error names as `what`, needs
    /// an effect the body does not list, unless that is already reported or
    /// a listed effect with no such name may be it misspelt. A default lists
    /// none, so each thing in it that needs one is reported.
    pub(super) fn needs(&mut self, body: &mut Body, effect: &str, pos: Pos, what: &str) {
        // A value at the top level is worked out when the program is built, by
        // the compiler, which gives the memory of what it writes itself.
        if let Some(f) = body.f
            && let Some(name) = crate::parser::value_name(&f.name)
        {
            let called = what.starts_with('`');
            if (written_name(effect) == "alloc" && !called) || !body.missing.is_empty() {
                return;
            }
            body.missing.push(effect.to_string());
            self.errors.push(
                Error::new(
                    f.pos,
                    format!(
                        "`{name}` is worked out when the program is built, so it carries no effect, and {what} at line {} needs the `{}` effect",
                        pos.line,
                        written_name(effect)
                    ),
                )
                .with_fix("do it in `main`, which lists its effects"),
            );
            return;
        }
        // The rounds of a `for` have no order, and an effect has one.
        if self.fors > 0 && written_name(effect) != "alloc" {
            self.errors.push(
                Error::new(
                    pos,
                    format!(
                        "a `for` may only allocate, and {what} needs the `{}` effect",
                        written_name(effect)
                    ),
                )
                .with_fix("write a `loop`, which runs in order"),
            );
            return;
        }
        // A group is a scheduler where none is in force and hands what it starts
        // to the one in force where one is, so it lists `task` for the copy that
        // is built for it, and no caller lists it for the group.
        if written_name(effect) == "task"
            && what == "`tasks`"
            && self
                .defs
                .function(pos, "tasks")
                .is_some_and(|f| of_std(self.defs.file.functions[f].pos))
        {
            return;
        }
        // A module of the library that lists an effect of another writes it
        // with that module after it, which is the effect the table names. An
        // effect that the file lists and does not import is written bare and is
        // no effect of the file, so it stands for the effect it would import,
        // and the missing import is reported once where it is listed. A bare
        // name of an effect the file has is that effect alone.
        let unimported =
            |l: &str| !l.contains('@') && !self.defs.declares(l) && l == written_name(effect);
        if body.listed.contains(&effect)
            || body
                .listed
                .iter()
                .any(|l| written_name(l) == effect || unimported(l))
        {
            if !body.used.iter().any(|u| u == effect) {
                body.used.push(effect.to_string());
            }
            return;
        }
        if body
            .extra
            .iter()
            .any(|e| e == effect || written_name(e) == effect)
            || body.unknown_effect
        {
            return;
        }
        if body.default.is_some() {
            self.errors.push(Error::new(
                pos,
                format!(
                    "a default carries no effect, and {what} needs the `{}` effect",
                    written_name(effect)
                ),
            ));
            return;
        }
        if body.kept > 0 {
            self.errors.push(Error::new(
                pos,
                format!(
                    "{what} needs the `{}` effect, and the type of a lambda that is bound, \
                     stored, or returned states none",
                    written_name(effect)
                ),
            ));
            return;
        }
        if body.missing.iter().any(|m| m == effect) {
            return;
        }
        body.missing.push(effect.to_string());
        let listed: Vec<&str> = body.listed.iter().map(|e| written_name(e)).collect();
        let missing: Vec<&str> = body.missing.iter().map(|e| written_name(e)).collect();
        let effects = self.defs.file.fix_effects(body.owner(), &listed, &missing);
        let effects: Vec<&str> = effects.iter().map(|e| e.as_str()).collect();
        body.missing_at.push(self.errors.len());
        if body.owner().name.starts_with("lambda@") {
            self.errors.push(Error::new(
                pos,
                format!(
                    "{what} needs the `{}` effect, and the type of a lambda that is bound, \
                     stored, or returned states none",
                    written_name(effect)
                ),
            ));
            return;
        }
        self.errors.push(
            Error::new(
                pos,
                format!(
                    "{what} needs the `{}` effect, which `{}` does not declare",
                    written_name(effect),
                    body.owner().name
                ),
            )
            .with_fix(format!("write `{}`", written(body.owner(), &effects))),
        );
    }
}

/// Replaces each group in the effects a function or a parameter lists with
/// the effects it holds, as a set, so that the rest of the checker sees plain
/// effects only. What was written is kept in `written_effects`. A group that
/// names itself, and an effect or a group named twice in one list, are
/// refused.
pub(super) fn expand_groups(file: &mut File, errors: &mut Vec<Error>) {
    let groups: HashMap<String, Vec<(String, Pos)>> = (file.effects.iter())
        .filter_map(|e| Some((e.name.clone(), e.group.clone()?)))
        .collect();
    if groups.is_empty() {
        return;
    }
    let mut circles: HashSet<String> = HashSet::new();
    for e in file.effects.iter().filter(|e| e.group.is_some()) {
        let mut chain = vec![e.name.clone()];
        if !circles.contains(&e.name) && circle(&groups, &mut chain, &mut Vec::new()) {
            circles.extend(chain.iter().cloned());
            let names: Vec<&str> = chain.iter().map(|n| written_name(n)).collect();
            errors.push(Error::new(
                e.pos,
                format!(
                    "the group `{}` names itself: {}",
                    written_name(&e.name),
                    names.join(" -> ")
                ),
            ));
        }
        direct_twice(e.group.as_deref().unwrap_or_default(), errors);
    }
    let mut written: HashMap<Pos, Vec<(String, Pos)>> = HashMap::new();
    let mut expand = |list: &[(String, Pos)], at: Pos| -> Option<Vec<(String, Pos)>> {
        if !list.iter().any(|(e, _)| groups.contains_key(e)) {
            return None;
        }
        written.insert(at, list.to_vec());
        let mut out = Vec::new();
        for (effect, pos) in list {
            flatten(&groups, effect, *pos, &mut out, &mut Vec::new());
        }
        Some(out)
    };
    let mut function = |f: &mut Function| {
        if let Some(out) = expand(&f.effects, f.pos) {
            f.effects = out;
        }
        for p in &mut f.params {
            if let Some(out) = expand(&p.effects, p.pos) {
                p.effects = out;
            }
        }
    };
    let touches = |f: &Function| {
        (f.effects
            .iter()
            .chain(f.params.iter().flat_map(|p| &p.effects)))
        .any(|(e, _)| groups.contains_key(e))
    };
    for f in &mut file.functions {
        if touches(f) {
            function(Arc::get_mut(f).expect("a function of the file is not shared"));
        }
    }
    for t in &mut file.traits {
        if t.functions.iter().any(touches) {
            (Arc::get_mut(t).expect("a trait of the file is not shared"))
                .functions
                .iter_mut()
                .for_each(&mut function);
        }
    }
    for i in &mut file.impls {
        if i.functions.iter().any(touches) {
            (Arc::get_mut(i).expect("an impl of the file is not shared"))
                .functions
                .iter_mut()
                .for_each(&mut function);
        }
    }
    file.written_effects = written;
}

/// Whether the chain, which ends in a group, reaches the group it starts at
/// again, which `chain` then says, ending where the circle closes.
fn circle(
    groups: &HashMap<String, Vec<(String, Pos)>>,
    chain: &mut Vec<String>,
    seen: &mut Vec<String>,
) -> bool {
    let last = chain.last().expect("a chain starts at a group").clone();
    if seen.contains(&last) {
        return false;
    }
    seen.push(last.clone());
    let Some(members) = groups.get(&last) else {
        return false;
    };
    for (m, _) in members {
        if *m == chain[0] {
            chain.push(m.clone());
            return true;
        }
        if groups.contains_key(m) {
            chain.push(m.clone());
            if circle(groups, chain, seen) {
                return true;
            }
            chain.pop();
        }
    }
    false
}

/// An effect or a group named twice in one list.
fn direct_twice(list: &[(String, Pos)], errors: &mut Vec<Error>) {
    for (i, (effect, pos)) in list.iter().enumerate() {
        if list[..i].iter().any(|(e, _)| e == effect) {
            let mut once: Vec<&str> = Vec::new();
            for (e, _) in list {
                if !once.contains(&written_name(e)) {
                    once.push(written_name(e));
                }
            }
            errors.push(
                Error::new(
                    *pos,
                    format!("the `{}` effect is already listed", written_name(effect)),
                )
                .with_fix(format!("write `<{}>`", once.join(", "))),
            );
        }
    }
}

/// Adds the effects `name` stands for to `out`, each once.
fn flatten(
    groups: &HashMap<String, Vec<(String, Pos)>>,
    name: &str,
    pos: Pos,
    out: &mut Vec<(String, Pos)>,
    open: &mut Vec<String>,
) {
    match groups.get(name) {
        Some(members) if !open.iter().any(|o| o == name) => {
            open.push(name.to_string());
            for (m, _) in members {
                flatten(groups, m, pos, out, open);
            }
            open.pop();
        }
        Some(_) => {}
        None if out.iter().any(|(e, _)| e == name) => {}
        None => out.push((name.to_string(), pos)),
    }
}

impl File {
    /// The effects a function or parameter at `pos` lists as they were
    /// written, which `effects` is when they name no group.
    pub(super) fn listed<'f>(
        &'f self,
        pos: Pos,
        effects: &'f [(String, Pos)],
    ) -> &'f [(String, Pos)] {
        self.written_effects.get(&pos).map_or(effects, |w| w)
    }
}

impl File {
    /// The effects the group `name` stands for, or nothing when `name` is not
    /// a group.
    pub(super) fn holds(&self, name: &str) -> Option<Vec<String>> {
        let groups: HashMap<String, Vec<(String, Pos)>> = (self.effects.iter())
            .filter_map(|e| Some((e.name.clone(), e.group.clone()?)))
            .collect();
        groups.contains_key(name).then(|| {
            let mut out = Vec::new();
            flatten(&groups, name, Pos::START, &mut out, &mut Vec::new());
            out.into_iter().map(|(e, _)| e).collect()
        })
    }
}

impl File {
    /// The effects a signature lists as it writes them, and the group in scope
    /// of the function that holds exactly `missing` beyond what the function
    /// lists, if one does, so that the fix may write its name. `listed` is the
    /// effects the function lists, as a set.
    pub(super) fn fix_effects(
        &self,
        f: &Function,
        listed: &[&str],
        missing: &[&str],
    ) -> Vec<String> {
        let mut out: Vec<String> = self
            .listed(f.pos, &f.effects)
            .iter()
            .map(|(e, _)| written_name(e).to_string())
            .collect();
        let named = |effects: &[&str], held: &[String]| {
            held.iter().all(|h| effects.contains(&h.as_str()))
                && effects.iter().all(|e| held.iter().any(|h| h == e))
        };
        let module = module_of(f.pos);
        let group = self.effects.iter().find_map(|g| {
            let held = self.holds(&g.name)?;
            let beyond: Vec<String> = (held.iter())
                .filter(|h| !listed.contains(&h.as_str()))
                .cloned()
                .collect();
            if beyond.is_empty() || !named(missing, &beyond) {
                return None;
            }
            let written = written_name(&g.name);
            if module_of(g.pos) == module {
                return Some(written.to_string());
            }
            self.uses
                .iter()
                .filter(|u| module_of(u.pos) == module)
                .flat_map(|u| &u.names)
                .find(|l| l.name == written)
                .map(|l| l.alias.as_ref().map_or(&l.name, |(a, _)| a).clone())
        });
        match group {
            Some(g) => out.push(g),
            None => out.extend(missing.iter().map(|m| m.to_string())),
        }
        out
    }
}
