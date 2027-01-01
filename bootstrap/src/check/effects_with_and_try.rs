//! Checks effects: the effects a function lists and those a call or a name
//! needs, and what a default may carry.

use super::*;
use crate::parser::{EffectDef, is_operation};

/// The effects the standard library declares, other than `Console`.
pub(super) const LIBRARY_EFFECTS: &[&str] = &["Fs", "Net", "Tasks", "Time", "Ui"];

/// The effects the compiler builds.
pub(super) const BUILT: &[&str] = &["Console", "Alloc", "Diverge", "Gpu"];

/// The effects built into the compiler.
pub(super) const BUILT_IN_EFFECTS: &[&str] = &["Alloc", "Gpu", "Diverge", "Exec"];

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
        effect: "Console",
        operation: "print",
        through: None,
    },
    Provided {
        effect: "Console",
        operation: "input",
        through: None,
    },
    Provided {
        effect: "Entropy",
        operation: "fill",
        through: None,
    },
    Provided {
        effect: "Fs",
        operation: "open_file",
        through: Some("system_open_file"),
    },
    Provided {
        effect: "Fs",
        operation: "create_file",
        through: Some("system_create_file"),
    },
    Provided {
        effect: "Fs",
        operation: "close_read",
        through: Some("system_close_read"),
    },
    Provided {
        effect: "Fs",
        operation: "close_write",
        through: Some("system_close_write"),
    },
    Provided {
        effect: "Fs",
        operation: "size",
        through: Some("system_size"),
    },
    Provided {
        effect: "Fs",
        operation: "read",
        through: Some("system_read"),
    },
    Provided {
        effect: "Fs",
        operation: "write",
        through: Some("system_write"),
    },
    Provided {
        effect: "Net",
        operation: "listen_on",
        through: Some("system_listen_on"),
    },
    Provided {
        effect: "Net",
        operation: "accept",
        through: Some("system_accept"),
    },
    Provided {
        effect: "Net",
        operation: "stop",
        through: Some("system_stop"),
    },
    Provided {
        effect: "Net",
        operation: "connect_to",
        through: Some("system_connect_to"),
    },
    Provided {
        effect: "Net",
        operation: "read",
        through: Some("system_read"),
    },
    Provided {
        effect: "Net",
        operation: "write",
        through: Some("system_write"),
    },
    Provided {
        effect: "Net",
        operation: "close",
        through: Some("system_close"),
    },
    Provided {
        effect: "Net",
        operation: "bind_to",
        through: Some("system_bind_to"),
    },
    Provided {
        effect: "Net",
        operation: "send",
        through: Some("system_send"),
    },
    Provided {
        effect: "Net",
        operation: "receive",
        through: Some("system_receive"),
    },
    Provided {
        effect: "Net",
        operation: "unbind",
        through: Some("system_unbind"),
    },
    Provided {
        effect: "Tasks",
        operation: "start",
        through: Some("system_start"),
    },
    Provided {
        effect: "Tasks",
        operation: "finish",
        through: Some("system_finish"),
    },
    Provided {
        effect: "Tasks",
        operation: "quiet",
        through: Some("system_quiet"),
    },
    Provided {
        effect: "Tasks",
        operation: "timed_out",
        through: Some("system_timed_out"),
    },
    Provided {
        effect: "Tasks",
        operation: "limit",
        through: Some("system_limit"),
    },
    Provided {
        effect: "Time",
        operation: "now",
        through: Some("system_now"),
    },
    Provided {
        effect: "Time",
        operation: "sleep",
        through: Some("system_sleep"),
    },
    Provided {
        effect: "Window",
        operation: "create",
        through: Some("system_create"),
    },
    Provided {
        effect: "Window",
        operation: "close",
        through: Some("system_close"),
    },
    Provided {
        effect: "Window",
        operation: "next_event",
        through: Some("system_next_event"),
    },
    Provided {
        effect: "Window",
        operation: "request_redraw",
        through: Some("system_request_redraw"),
    },
    Provided {
        effect: "Window",
        operation: "render",
        through: Some("system_render"),
    },
    Provided {
        effect: "Hardware",
        operation: "mmio_write_u8",
        through: None,
    },
    Provided {
        effect: "Hardware",
        operation: "mmio_read_u8",
        through: None,
    },
    Provided {
        effect: "Hardware",
        operation: "mmio_write_u32",
        through: None,
    },
    Provided {
        effect: "Hardware",
        operation: "mmio_read_u32",
        through: None,
    },
    Provided {
        effect: "Hardware",
        operation: "halt",
        through: None,
    },
    Provided {
        effect: "Process",
        operation: "run",
        through: Some("system_run"),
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

/// A resolved effect: either one declared in the file (by its index in
/// `file.effects`), or a built-in / undeclared effect by name.
#[derive(Clone, Debug, PartialEq, Eq, Hash, PartialOrd, Ord)]
pub(super) enum Effect {
    Declared(usize),
    Named(String),
}

impl Effect {
    /// The effect's name as written where it is declared (or as written in the
    /// signature when not declared).
    pub(super) fn written<'a>(&'a self, file: &'a File) -> &'a str {
        match self {
            Effect::Declared(i) => &file.effects[*i].name,
            Effect::Named(name) => name.as_str(),
        }
    }

    pub(super) fn declared(&self) -> Option<usize> {
        match self {
            Effect::Declared(i) => Some(*i),
            Effect::Named(_) => None,
        }
    }

    pub(super) fn is_alloc(&self) -> bool {
        matches!(self, Effect::Named(name) if name == "Alloc")
    }

    /// Whether two resolved effects are the same effect, treating the built-in
    /// `Console` (used by compiler built-ins like `__eprint`) as the same
    /// effect as `std.console`'s declared `Console`.
    pub(super) fn matches(&self, other: &Effect, file: &File) -> bool {
        self == other
            || match (self, other) {
                (Effect::Declared(i), Effect::Named(n))
                | (Effect::Named(n), Effect::Declared(i))
                    if n == "Console" =>
                {
                    let e = &file.effects[*i];
                    of_std(e.pos) && e.name == "Console"
                }
                _ => false,
            }
    }
}

/// Resolves an effect or effect-group name written at `pos` in its module's
/// scope, returning its index in `file.effects`.
pub(super) fn resolve_effect_index(
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    pos: Pos,
    name: &str,
) -> Option<usize> {
    effect_names.get_at(resolution, pos, name)
}

/// Whether a call is of `Alloc`, the effect the compiler builds, which no file
/// declares, so that its handler has the body to run and no operation.
pub(super) fn is_arena_call(defs: &Defs, call: &Call) -> bool {
    written_name(&call.callee) == "Alloc"
        && defs.effect_at(call.name_pos, &call.callee).is_none()
        && defs.function(call.name_pos, &call.callee).is_none()
}

/// Whether a call is of `Gpu`, the built-in device effect handled explicitly on
/// the CPU by `std.gpu.cpu`.
pub(super) fn is_gpu_cpu_call(defs: &Defs, call: &Call) -> bool {
    written_name(&call.callee) == "Gpu"
        && defs.effect_at(call.name_pos, &call.callee).is_none()
        && defs.function(call.name_pos, &call.callee).is_none()
}

/// Whether a call is `device(gpu)` (from `with device(gpu)`), built into the
/// compiler when no function, struct, effect, or trait method in scope shadows `device`.
pub(super) fn is_device_call(defs: &Defs, call: &Call) -> bool {
    call.qualifier.is_none()
        && call.through.is_none()
        && written_name(&call.callee) == "device"
        && defs.effect_at(call.name_pos, &call.callee).is_none()
        && defs.function(call.name_pos, &call.callee).is_none()
        && defs.struct_at(call.name_pos, &call.callee).is_none()
        && defs
            .trait_fns_at(call.name_pos, &call.callee)
            .next()
            .is_none()
}

/// The signature of a call of `Alloc`: the body to run, which may carry
/// `Alloc`, and gives what the call gives.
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
        proofs: Vec::new(),
        mutable: Vec::new(),
        params: vec![("body".to_string(), Ty::Fn(vec![Ty::Param(0)]))],
        param_defaults: vec![None],
        named_from: None,
        gives: Ty::Param(0),
        gives_param: None,
        gives_held: Vec::new(),
        effects: Vec::new(),
        fn_effects: vec![vec![Effect::Named("Alloc".to_string())]],
    }
}

/// The signature of a call of `Gpu`: the body to run on the CPU, which may
/// carry `Gpu`, and gives what the call gives.
pub(super) fn gpu_cpu_signature() -> Signature {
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
        proofs: Vec::new(),
        mutable: Vec::new(),
        params: vec![("body".to_string(), Ty::Fn(vec![Ty::Param(0)]))],
        param_defaults: vec![None],
        named_from: None,
        gives: Ty::Param(0),
        gives_param: None,
        gives_held: Vec::new(),
        effects: Vec::new(),
        fn_effects: vec![vec![Effect::Named("Gpu".to_string())]],
    }
}

impl<'a> Defs<'a> {
    /// The place among `file.effects` of the effect or group that `name` at
    /// `pos` names in its module's scope.
    pub(super) fn effect_at(&self, pos: Pos, name: &str) -> Option<usize> {
        resolve_effect_index(&self.resolution, &self.effect_names, pos, name)
    }

    /// The place among `file.effects` of a plain (non-group) effect that `name`
    /// at `pos` names in its module's scope.
    pub(super) fn effect_def_at(&self, pos: Pos, name: &str) -> Option<usize> {
        self.effect_at(pos, name)
            .filter(|&i| self.file.effects[i].group.is_none())
    }

    /// Resolves a list of written effects (expanding any effect groups into
    /// their plain effects, deduplicated).
    pub(super) fn resolve_effects(&self, list: &[(String, Pos)]) -> Vec<Effect> {
        let mut out = Vec::new();
        for (name, pos) in list {
            match self.effect_at(*pos, name) {
                Some(i) if self.file.effects[i].group.is_some() => {
                    for e in self.group_holds(i) {
                        if !out.contains(&e) {
                            out.push(e);
                        }
                    }
                }
                Some(i) => {
                    let e = Effect::Declared(i);
                    if !out.contains(&e) {
                        out.push(e);
                    }
                }
                None => {
                    let e = Effect::Named(name.clone());
                    if !out.contains(&e) {
                        out.push(e);
                    }
                }
            }
        }
        out
    }

    /// The plain effects that the group at index `g` in `file.effects` stands
    /// for, each once.
    pub(super) fn group_holds(&self, g: usize) -> Vec<Effect> {
        let mut out = Vec::new();
        flatten_group(
            self.file,
            &self.resolution,
            &self.effect_names,
            g,
            &mut out,
            &mut Vec::new(),
        );
        out
    }

    /// How `pos`'s module writes `effect` (respecting any `as` alias in scope).
    pub(super) fn effect_written_in(&self, pos: Pos, effect: &Effect) -> String {
        let Effect::Declared(i) = effect else {
            return effect.written(self.file).to_string();
        };
        let def = &self.file.effects[*i];
        let (here, at) = (module_of(pos), module_of(def.pos));
        if here == at {
            return def.name.clone();
        }
        if here == 0 {
            if let Some(m) = self.resolution.modules.get(&at)
                && let Some((_, alias)) = m.aliased.iter().find(|(from, _)| from == &def.name)
            {
                return alias.clone();
            }
            return def.name.clone();
        }
        if let Some(m) = self.resolution.modules.get(&here)
            && let Some((w, _, _)) = m
                .imports
                .iter()
                .find(|(_, orig, home)| *home == at && orig == &def.name)
        {
            return w.clone();
        }
        def.name.clone()
    }

    /// Whether the copy is of an operation of an effect.
    pub(super) fn is_operation_of(&self, instance: &Instance) -> bool {
        matches!(instance.template, Template::Free(f) if self.is_operation(f))
    }

    /// The effect an operation is of, by its place among the file's, and its
    /// place among the effect's operations.
    pub(super) fn operation_of(&self, f: usize) -> (usize, usize) {
        let f = &self.file.functions[f];
        let (eff_name, eff_pos) = &f.effects[0];
        let effect = self.effect_at(*eff_pos, eff_name).expect("declared");
        let at = (self.file.effects[effect].operations.iter())
            .position(|o| *o == f.name)
            .expect("listed");
        (effect, at)
    }

    /// Whether a function of the file is an operation of an effect.
    pub(super) fn is_operation(&self, f: usize) -> bool {
        is_operation(&self.file.functions[f])
    }

    /// Whether an effect is `Tasks` of `std.task`, whose handlers are the
    /// schedulers, whose state goes through each poll.
    pub(super) fn is_scheduler(&self, effect: usize) -> bool {
        self.file
            .effects
            .get(effect)
            .is_some_and(|def| of_std(def.pos) && written_name(&def.name) == "Tasks")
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
        let file = format!("{}.smith", module.replace('.', "/"));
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
                    check_outs: r.check_outs,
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
        fn_effects[params.len() - 1] = vec![Effect::Declared(effect)];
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
            proofs: Vec::new(),
            mutable: Vec::new(),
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
        fn_effects[params.len() - 1] = vec![Effect::Declared(effect)];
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
            proofs: Vec::new(),
            mutable: Vec::new(),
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
    pub(super) fn handled(&self, effect: &Effect) -> bool {
        effect
            .declared()
            .is_some_and(|i| !self.provided_effect(&self.file.effects[i]))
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

    /// The effect name as written in source at `pos`: `mod.Effect` for a
    /// module-qualified effect, or `name` itself otherwise. Never leaks
    /// internal `@module` suffixes.
    pub(super) fn effect_source_name(&self, name: &str, pos: Pos) -> String {
        effect_source_name(self.file, name, pos)
    }

    /// The effects a signature lists as it writes them, and the group in scope
    /// of the function that holds exactly `missing` beyond what the function
    /// lists, if one does, so that the fix may write its name. `listed` is the
    /// effects the function lists, as a set.
    pub(super) fn fix_effects(
        &self,
        f: &Function,
        listed: &[Effect],
        missing: &[Effect],
    ) -> Vec<String> {
        let mut out: Vec<String> = f
            .effects
            .iter()
            .map(|(e, pos)| self.effect_source_name(e, *pos))
            .collect();
        let named = |effects: &[Effect], held: &[Effect]| {
            held.iter().all(|h| effects.contains(h)) && effects.iter().all(|e| held.contains(e))
        };
        let module = module_of(f.pos);
        let group = self.file.effects.iter().enumerate().find_map(|(idx, g)| {
            g.group.as_ref()?;
            let held = self.group_holds(idx);
            let beyond: Vec<Effect> = held.into_iter().filter(|h| !listed.contains(h)).collect();
            if beyond.is_empty() || !named(missing, &beyond) {
                return None;
            }
            let g_mod = module_of(g.pos);
            if g_mod == module {
                return Some(g.name.clone());
            }
            if module == 0 {
                self.resolution
                    .entry_imports
                    .iter()
                    .find_map(|(written, (home, orig))| {
                        (*home == g_mod && orig == &g.name).then(|| written.clone())
                    })
            } else {
                self.resolution
                    .modules
                    .get(&module)?
                    .imports
                    .iter()
                    .find_map(|(written, orig, home)| {
                        (*home == g_mod && orig == &g.name).then(|| written.clone())
                    })
            }
        });
        match group {
            Some(g) => out.push(g),
            None => out.extend(missing.iter().map(|m| self.effect_written_in(f.pos, m))),
        }
        out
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

/// The errors of the effects a file declares: an effect named twice in the same
/// module, and the effects `main` carries that nothing answers.
pub(super) fn declarations(
    file: &File,
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    main: usize,
    allow_unhandled: bool,
    errors: &mut Vec<Error>,
) {
    for (i, e) in file.effects.iter().enumerate() {
        if file.effects[..i]
            .iter()
            .any(|d| module_of(d.pos) == module_of(e.pos) && d.name == e.name)
        {
            errors.push(Error::new(
                e.pos,
                format!(
                    "there is already an effect named `{}`",
                    written_name(&e.name)
                ),
            ));
        }
    }
    if allow_unhandled {
        return;
    }
    let mut reported: Vec<usize> = Vec::new();
    for (name, pos) in &file.functions[main].effects {
        let Some(idx) = resolve_effect_index(resolution, effect_names, *pos, name) else {
            continue;
        };
        let mut expanded = Vec::new();
        if file.effects[idx].group.is_some() {
            flatten_group(
                file,
                resolution,
                effect_names,
                idx,
                &mut expanded,
                &mut Vec::new(),
            );
        } else {
            expanded.push(Effect::Declared(idx));
        }
        for eff in expanded {
            let Some(i) = eff.declared() else {
                continue;
            };
            let declared = &file.effects[i];
            if !answered(declared) && !reported.contains(&i) {
                reported.push(i);
                errors.push(Error::new(
                    *pos,
                    format!(
                        "`main` carries the `{}` effect, which the target does not provide and no handler answers",
                        written_name(&declared.name)
                    ),
                ));
            }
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
    ) -> Vec<Effect> {
        match (param, value) {
            (Some(i), Expr::Lambda(_)) => signature.fn_effects.get(i).cloned().unwrap_or_default(),
            _ => Vec::new(),
        }
    }

    /// Checks the effects written on the function types of the parameters.
    pub(super) fn parameter_effects(&mut self, def: &Function) {
        for p in &def.params {
            self.effects(&p.effects);
        }
    }

    /// Checks a call of the name of an effect, which handles it: the lambdas
    /// for the operations and the body, which gives what the call gives.
    pub(super) fn handler_call(&mut self, body: &mut Body<'a>, call: &Call, effect: usize) -> Ty {
        if self.in_gpu > 0 {
            self.errors.push(Error::new(
                call.pos,
                format!(
                    "`with device(gpu)` allows no effects or handlers, and `{}` handles an effect",
                    written_name(&call.callee)
                ),
            ));
            self.refusals += 1;
            return self.unknown_call(body, call);
        }
        // A handler of `Tasks` is written in `std/`: one that a program writes
        // could give `finish` a number that no `start` gave, drop a frame, or
        // give one child's frame for another's number.
        let def = &self.defs.file.effects[effect];
        if of_std(def.pos) && written_name(&def.name) == "Tasks" && !of_std(call.pos) {
            self.errors.push(
                Error::new(
                    call.name_pos,
                    "`Tasks` is handled only by the schedulers of `std.task`, since a handler that is not one of them could give a frame for the wrong number",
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
        if self.in_gpu > 0 {
            self.errors.push(Error::new(
                call.pos,
                "`with device(gpu)` allows no `Alloc` or arena",
            ));
            self.refusals += 1;
            return self.unknown_call(body, call);
        }
        let signature = arena_signature();
        let sol = self.arguments(body, call, &signature, false, None, None);
        signature.gives.solved(&sol)
    }

    /// Checks a call of `Gpu`, which handles the `Gpu` effect explicitly on the CPU.
    pub(super) fn gpu_cpu_call(&mut self, body: &mut Body<'a>, call: &Call) -> Ty {
        if self.in_gpu > 0 {
            self.errors.push(Error::new(
                call.pos,
                "`with device(gpu)` allows no effects or handlers, and `Gpu` handles an effect",
            ));
            self.refusals += 1;
            return self.unknown_call(body, call);
        }
        let signature = gpu_cpu_signature();
        let sol = self.arguments(body, call, &signature, false, None, None);
        signature.gives.solved(&sol)
    }

    /// Checks `with device(gpu)` or `device(gpu) { ... }`: requires the `Gpu`
    /// effect on the enclosing function (unless already inside a GPU scope),
    /// validates `gpu` and the body block, and checks the body under
    /// `self.in_gpu > 0` so no effects are permitted inside.
    pub(super) fn device_call(&mut self, body: &mut Body<'a>, call: &Call, want: &Want) -> Ty {
        self.device_calls.insert(addr(call));
        if self.in_gpu == 0 {
            self.needs_named(body, "Gpu", call.pos, "`device(gpu)`");
        }
        let Some(first) = call.args.first() else {
            self.errors.push(
                Error::new(call.pos, "`device` takes `gpu`")
                    .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        };
        let is_gpu_name = first.name.is_none()
            && first.mutable.is_none()
            && first.take.is_none()
            && matches!(&first.value, Expr::Name { name, .. } if name == "gpu");
        if !is_gpu_name {
            self.errors.push(
                Error::new(first.value.pos(), "`device` takes `gpu`")
                    .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        }
        if call.args.len() < 2 {
            self.errors.push(
                Error::new(
                    call.pos,
                    "`device(gpu)` takes a block, as `with device(gpu)` or `device(gpu) { ... }`",
                )
                .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        }
        if call.args.len() > 2 {
            self.errors.push(
                Error::new(
                    call.args[2].value.pos(),
                    "`device(gpu)` takes no extra arguments",
                )
                .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        }
        let Expr::Lambda(l) = &call.args[1].value else {
            self.errors.push(
                Error::new(
                    call.args[1].value.pos(),
                    "`device(gpu)` takes a block with no parameters",
                )
                .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        };
        if !l.params.is_empty() {
            self.errors.push(
                Error::new(l.pos, "`device(gpu)` takes a block with no parameters")
                    .with_fix("write `with device(gpu)` or `device(gpu) { ... }`"),
            );
            return Ty::Unknown;
        }
        let result_want = match want {
            Want::Ty(t) => t.clone(),
            Want::Unused => Ty::Nothing,
            Want::Proof => Ty::Proof,
            Want::Any => Ty::Unknown,
        };
        self.in_gpu += 1;
        let fn_ty = self.lambda(body, l, &[result_want], false);
        self.in_gpu -= 1;
        self.types.insert(addr(&call.args[1].value), fn_ty.clone());
        match fn_ty {
            Ty::Fn(mut items) => items.pop().unwrap_or(Ty::Unknown),
            _ => Ty::Unknown,
        }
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
        let mut listed: Vec<(Option<usize>, &str)> = Vec::new();
        for (effect, pos) in effects {
            let effect = effect.as_str();
            if effect.contains('@') && self.defs.refused_qualified.contains(pos) {
                continue;
            }
            let resolved = self.defs.effect_at(*pos, effect);
            let duplicate = listed
                .iter()
                .any(|(prev_id, prev_name)| match (prev_id, resolved) {
                    (Some(a), Some(b)) => *a == b,
                    _ => *prev_name == effect,
                });
            if duplicate {
                let mut seen: Vec<(Option<usize>, &str)> = Vec::new();
                let mut once: Vec<String> = Vec::new();
                for (e, p) in effects {
                    let id = self.defs.effect_at(*p, e);
                    let already = seen.iter().any(|(prev_id, prev_name)| match (prev_id, id) {
                        (Some(a), Some(b)) => *a == b,
                        _ => *prev_name == e.as_str(),
                    });
                    if !already {
                        seen.push((id, e.as_str()));
                        once.push(self.defs.effect_source_name(e, *p));
                    }
                }
                let shown = self.defs.effect_source_name(effect, *pos);
                self.errors.push(
                    Error::new(*pos, format!("the `{shown}` effect is already listed"))
                        .with_fix(format!("write `<{}>`", once.join(", "))),
                );
                continue;
            }
            listed.push((resolved, effect));
            if BUILT.contains(&effect) || resolved.is_some() {
                continue;
            }
            if !effect.contains('@')
                && let Some((module, _)) = effect.split_once('.')
            {
                self.errors.push(
                    Error::new(*pos, format!("`{module}` is not an imported module"))
                        .with_fix("to write a name after a module, import the module with `use`"),
                );
            } else if LIBRARY_EFFECTS.contains(&effect) || BUILT_IN_EFFECTS.contains(&effect) {
                self.errors
                    .push(Error::unsupported(*pos, &format!("the `{effect}` effect")));
            } else {
                let shown = self.defs.effect_source_name(effect, *pos);
                self.errors.push(Error::new(
                    *pos,
                    format!("there is no effect named `{shown}`"),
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
        let unlisted = (signature.effects.iter())
            .find(|e| !body.extra.iter().any(|x| x.matches(e, self.defs.file)));
        let (Some(_), Some(effect)) = (&body.default, unlisted) else {
            return false;
        };
        let written = self.defs.effect_written_in(call.pos, effect);
        self.errors.push(Error::new(
            call.pos,
            format!(
                "a default carries no effect, and `{}` needs the `{written}` effect",
                call.callee
            ),
        ));
        true
    }

    /// Shorthand for `needs` with a built-in effect name (`Alloc`, `Diverge`).
    pub(super) fn needs_named(&mut self, body: &mut Body, effect: &str, pos: Pos, what: &str) {
        self.needs(body, &Effect::Named(effect.to_string()), pos, what);
    }

    /// Reports that what is at `pos`, which an error names as `what`, needs
    /// an effect the body does not list, unless that is already reported or
    /// a listed effect with no such name may be it misspelt. A default lists
    /// none, so each thing in it that needs one is reported.
    pub(super) fn needs(&mut self, body: &mut Body, effect: &Effect, pos: Pos, what: &str) {
        let effect_name = effect.written(self.defs.file);
        // Code inside `code { ... }` is quoted and checked at the call site after splicing.
        if body.in_code > 0 {
            return;
        }
        // A function over code runs when the program is built, by the compiler,
        // which gives the memory it uses while building code (outside `code { ... }`).
        if body.is_code_fn && effect_name == "Alloc" {
            return;
        }
        // A value at the top level is worked out when the program is built, by
        // the compiler, which gives the memory of what it writes itself.
        if let Some(f) = body.f
            && let Some(name) = crate::parser::value_name(&f.name)
        {
            let called = what.starts_with('`');
            if (effect_name == "Alloc" && !called) || !body.missing.is_empty() {
                return;
            }
            body.missing.push(effect.clone());
            let written = self.defs.effect_written_in(f.pos, effect);
            self.errors.push(
                Error::new(
                    f.pos,
                    format!(
                        "`{name}` is worked out when the program is built, so it carries no effect, and {what} at line {} needs the `{written}` effect",
                        pos.line,
                    ),
                )
                .with_fix("do it in `main`, which lists its effects"),
            );
            return;
        }
        // Code inside `with device(gpu)` may carry no effects (no `Alloc` or I/O).
        if self.in_gpu > 0 {
            let written = self.defs.effect_written_in(pos, effect);
            self.errors.push(Error::new(
                pos,
                format!(
                    "`with device(gpu)` allows no effects, and {what} needs the `{written}` effect"
                ),
            ));
            return;
        }
        // The rounds of a `for` have no order, and an effect has one.
        if self.fors > 0 && effect_name != "Alloc" {
            let written = self.defs.effect_written_in(pos, effect);
            self.errors.push(
                Error::new(
                    pos,
                    format!("a `for` may only allocate, and {what} needs the `{written}` effect"),
                )
                .with_fix("write a `loop`, which runs in order"),
            );
            return;
        }
        // A group is a scheduler where none is in force and hands what it starts
        // to the one in force where one is, so it lists `Tasks` for the copy that
        // is built for it, and no caller lists it for the group.
        if effect_name == "Tasks"
            && what == "`tasks`"
            && self
                .defs
                .function(pos, "tasks")
                .is_some_and(|f| of_std(self.defs.file.functions[f].pos))
        {
            return;
        }
        // An effect that the file lists and does not import is unresolved
        // (`Effect::Named`), so it stands for the effect it would import, and
        // the missing import is reported once where it is listed. A declared
        // effect of another module is distinct from a declared effect of this
        // module with the same name.
        let unimported = |l: &Effect| matches!(l, Effect::Named(n) if n == effect_name);
        if body
            .listed
            .iter()
            .any(|l| l.matches(effect, self.defs.file) || unimported(l))
        {
            if !body.used.iter().any(|u| u.matches(effect, self.defs.file)) {
                body.used.push(effect.clone());
            }
            return;
        }
        if body.extra.iter().any(|e| {
            e.matches(effect, self.defs.file) || matches!(e, Effect::Named(n) if n == effect_name)
        }) || body.unknown_effect
        {
            return;
        }
        let shown = self.defs.effect_written_in(pos, effect);
        if body.default.is_some() {
            self.errors.push(Error::new(
                pos,
                format!("a default carries no effect, and {what} needs the `{shown}` effect"),
            ));
            return;
        }
        if body.kept > 0 {
            self.errors.push(Error::new(
                pos,
                format!(
                    "{what} needs the `{shown}` effect, and the type of a lambda that is bound, \
                     stored, or returned states none",
                ),
            ));
            return;
        }
        if body.missing.contains(effect) {
            return;
        }
        body.missing.push(effect.clone());
        let effects = self
            .defs
            .fix_effects(body.owner(), &body.listed, &body.missing);
        let effects: Vec<&str> = effects.iter().map(|e| e.as_str()).collect();
        body.missing_at.push(self.errors.len());
        if body.owner().name.starts_with("lambda@") {
            self.errors.push(Error::new(
                pos,
                format!(
                    "{what} needs the `{shown}` effect, and the type of a lambda that is bound, \
                     stored, or returned states none",
                ),
            ));
            return;
        }
        self.errors.push(
            Error::new(
                pos,
                format!(
                    "{what} needs the `{shown}` effect, which `{}` does not declare",
                    body.owner().name
                ),
            )
            .with_fix(format!("write `{}`", written(body.owner(), &effects))),
        );
    }
}

/// Checks every effect group in the file: refuses groups that name themselves
/// (directly or through other groups) and effects or groups named twice in one
/// list.
pub(super) fn check_groups(
    file: &File,
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    errors: &mut Vec<Error>,
) {
    let has_groups = file.effects.iter().any(|e| e.group.is_some());
    if !has_groups {
        return;
    }
    let mut circles: HashSet<usize> = HashSet::new();
    for (idx, e) in file.effects.iter().enumerate() {
        let Some(members) = &e.group else {
            continue;
        };
        let mut chain = vec![idx];
        if !circles.contains(&idx)
            && circle(file, resolution, effect_names, &mut chain, &mut Vec::new())
        {
            circles.extend(chain.iter().copied());
            let names: Vec<&str> = chain
                .iter()
                .map(|&i| file.effects[i].name.as_str())
                .collect();
            errors.push(Error::new(
                e.pos,
                format!(
                    "the group `{}` names itself: {}",
                    e.name,
                    names.join(" -> ")
                ),
            ));
        }
        direct_twice(file, resolution, effect_names, members, errors);
    }
}

/// The effect name as written in source at `pos`: `mod.Effect` for a
/// module-qualified effect, or `name` itself otherwise. Never leaks
/// internal `@module` suffixes.
fn effect_source_name(file: &File, name: &str, pos: Pos) -> String {
    if name.contains('@') {
        if let Some(q) = file.qualified.iter().find(|q| q.written.1 == pos) {
            return format!("{}.{}", q.written.0, q.name.0);
        }
        return written_name(name).to_string();
    }
    name.to_string()
}

/// Whether the chain, which ends in a group, reaches the group it starts at
/// again, which `chain` then says, ending where the circle closes.
fn circle(
    file: &File,
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    chain: &mut Vec<usize>,
    seen: &mut Vec<usize>,
) -> bool {
    let last = *chain.last().expect("a chain starts at a group");
    if seen.contains(&last) {
        return false;
    }
    seen.push(last);
    let Some(members) = file.effects[last].group.as_deref() else {
        return false;
    };
    for (m, pos) in members {
        let Some(target) = resolve_effect_index(resolution, effect_names, *pos, m) else {
            continue;
        };
        if target == chain[0] {
            chain.push(target);
            return true;
        }
        if file.effects[target].group.is_some() {
            chain.push(target);
            if circle(file, resolution, effect_names, chain, seen) {
                return true;
            }
            chain.pop();
        }
    }
    false
}

/// An effect or a group named twice in one list.
fn direct_twice(
    file: &File,
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    list: &[(String, Pos)],
    errors: &mut Vec<Error>,
) {
    let mut listed: Vec<(Option<usize>, &str)> = Vec::new();
    for (effect, pos) in list {
        let resolved = resolve_effect_index(resolution, effect_names, *pos, effect);
        let duplicate = listed
            .iter()
            .any(|(prev_id, prev_name)| match (prev_id, resolved) {
                (Some(a), Some(b)) => *a == b,
                _ => *prev_name == effect.as_str(),
            });
        if duplicate {
            let mut seen: Vec<(Option<usize>, &str)> = Vec::new();
            let mut once: Vec<String> = Vec::new();
            for (e, p) in list {
                let id = resolve_effect_index(resolution, effect_names, *p, e);
                let already = seen.iter().any(|(prev_id, prev_name)| match (prev_id, id) {
                    (Some(a), Some(b)) => *a == b,
                    _ => *prev_name == e.as_str(),
                });
                if !already {
                    seen.push((id, e.as_str()));
                    once.push(effect_source_name(file, e, *p));
                }
            }
            let shown = effect_source_name(file, effect, *pos);
            errors.push(
                Error::new(*pos, format!("the `{shown}` effect is already listed"))
                    .with_fix(format!("write `<{}>`", once.join(", "))),
            );
            continue;
        }
        listed.push((resolved, effect.as_str()));
    }
}

/// Adds the plain effects that group `g` stands for to `out`, each once.
fn flatten_group(
    file: &File,
    resolution: &Resolution,
    effect_names: &ScopeTable<'_, usize>,
    g: usize,
    out: &mut Vec<Effect>,
    open: &mut Vec<usize>,
) {
    if open.contains(&g) {
        return;
    }
    let Some(members) = file.effects[g].group.as_deref() else {
        return;
    };
    open.push(g);
    for (m, pos) in members {
        match resolve_effect_index(resolution, effect_names, *pos, m) {
            Some(i) if file.effects[i].group.is_some() => {
                flatten_group(file, resolution, effect_names, i, out, open);
            }
            Some(i) => {
                let eff = Effect::Declared(i);
                if !out.contains(&eff) {
                    out.push(eff);
                }
            }
            None => {
                let eff = Effect::Named(m.clone());
                if !out.contains(&eff) {
                    out.push(eff);
                }
            }
        }
    }
    open.pop();
}

/// An expression (`Expr::Interp` or `<Alloc>`-only `Expr::Call`) whose inputs
/// are all known at compile time and whose result type is immutable, so
/// lowering evaluates it at compile time and discharges `<Alloc>` at this site.
#[derive(Clone, Debug)]
pub(super) struct ComptimeSite {
    pub(super) pos: Pos,
    pub(super) what: String,
    pub(super) owner_name: String,
    pub(super) fix: Option<String>,
}

/// Whether a type is immutable and can be baked into static read-only data:
/// `str`, `Slice[T]`, numbers, `bool`, arrays/matrices, proofs, `()`, and
/// non-recursive structs/enums/tuples thereof — never mutable `List[T]`,
/// functions, or unresolved type parameters.
pub(super) fn is_comptime_immutable(defs: &Defs, ty: &Ty) -> bool {
    fn check(defs: &Defs, ty: &Ty, seen: &mut Vec<Ty>, hit_cycle: &mut bool) -> bool {
        if let Some(&cached) = defs.comptime_immutable_cache.borrow().get(ty) {
            return cached;
        }
        if defs.is_proof_ty(ty) {
            return true;
        }
        match ty {
            Ty::Text | Ty::Int(_) | Ty::Float(_) | Ty::Unit(_, _) => true,
            Ty::Slice(args) | Ty::Array(args, _) | Ty::Matrix(args, _) | Ty::DynArray(args, _) => {
                args.iter().all(|t| check(defs, t, seen, hit_cycle))
            }
            Ty::Tuple(items) => items.iter().all(|t| check(defs, t, seen, hit_cycle)),
            Ty::Struct(s, args) => {
                if seen.contains(ty) {
                    *hit_cycle = true;
                    return false;
                }
                seen.push(ty.clone());
                let mut child_cycle = false;
                let ok = defs.fields[*s]
                    .iter()
                    .all(|f| check(defs, &f.subst(args), seen, &mut child_cycle));
                seen.pop();
                if child_cycle && !seen.is_empty() {
                    *hit_cycle = true;
                } else {
                    defs.comptime_immutable_cache
                        .borrow_mut()
                        .insert(ty.clone(), ok);
                }
                ok
            }
            Ty::Enum(e, args) => {
                if seen.contains(ty) {
                    *hit_cycle = true;
                    return false;
                }
                seen.push(ty.clone());
                let mut child_cycle = false;
                let ok = defs.cases[*e].iter().all(|c| {
                    c.as_ref()
                        .is_none_or(|p| check(defs, &p.subst(args), seen, &mut child_cycle))
                });
                seen.pop();
                if child_cycle && !seen.is_empty() {
                    *hit_cycle = true;
                } else {
                    defs.comptime_immutable_cache
                        .borrow_mut()
                        .insert(ty.clone(), ok);
                }
                ok
            }
            Ty::Nothing
            | Ty::List(_)
            | Ty::Fn(_)
            | Ty::Named(_)
            | Ty::Param(_)
            | Ty::Proof
            | Ty::Flex(_)
            | Ty::Unknown => false,
        }
    }
    let mut hit_cycle = false;
    check(defs, ty, &mut Vec::new(), &mut hit_cycle)
}

/// Whether a function's body (and any direct free-function callees it reaches)
/// contains no `hole`, kernel calls, async frame intrinsics, effect operations,
/// or handler installations, so it is safe to evaluate at compile time.
pub(super) fn fn_is_comptime_safe(defs: &Defs, f: &Function) -> bool {
    let mut visited = Set::default();
    body_is_comptime_safe(defs, &f.body, &mut visited)
}

fn body_is_comptime_safe(defs: &Defs, stmts: &[Stmt], visited: &mut Set<usize>) -> bool {
    stmts
        .iter()
        .all(|s| stmt_is_comptime_safe(defs, s, visited))
}

fn stmt_is_comptime_safe(defs: &Defs, stmt: &Stmt, visited: &mut Set<usize>) -> bool {
    match stmt {
        Stmt::Define { value, .. } | Stmt::Destructure { value, .. } | Stmt::Expr(value) => {
            expr_is_comptime_safe(defs, value, visited)
        }
        Stmt::Assign { at, value, .. } => {
            at.as_deref().is_none_or(|(arr, idx)| {
                expr_is_comptime_safe(defs, arr, visited)
                    && expr_is_comptime_safe(defs, idx, visited)
            }) && expr_is_comptime_safe(defs, value, visited)
        }
    }
}

fn expr_is_comptime_safe(defs: &Defs, expr: &Expr, visited: &mut Set<usize>) -> bool {
    match expr {
        Expr::Hole { .. } | Expr::Unbuilt { .. } => false,
        Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. } => true,
        Expr::Interp { parts, .. } => parts.iter().all(|p| match p {
            Part::Text(_) => true,
            Part::Expr(e) => expr_is_comptime_safe(defs, e, visited),
        }),
        Expr::Call(call) => {
            if is_kernel(call)
                || super::frames::kind(call).is_some()
                || is_ending_call(call, "__eprint")
                || is_ending_call(call, "__end")
                || is_arena_call(defs, call)
                || is_gpu_cpu_call(defs, call)
                || is_device_call(defs, call)
            {
                return false;
            }
            if call.qualifier.is_none()
                && defs.effect_def_at(call.name_pos, &call.callee).is_some()
                && defs.function(call.name_pos, &call.callee).is_none()
            {
                return false;
            }
            if call.qualifier.is_none()
                && let Some(callee) = defs.function(call.name_pos, &call.callee)
            {
                if defs.is_operation(callee) {
                    return false;
                }
                if visited.insert(callee)
                    && !body_is_comptime_safe(defs, &defs.file.functions[callee].body, visited)
                {
                    return false;
                }
            }
            call.through
                .as_deref()
                .is_none_or(|t| expr_is_comptime_safe(defs, t, visited))
                && call
                    .args
                    .iter()
                    .all(|a| expr_is_comptime_safe(defs, &a.value, visited))
        }
        Expr::Field { of, .. } => expr_is_comptime_safe(defs, of, visited),
        Expr::Case { payload, .. } => payload
            .as_deref()
            .is_none_or(|p| expr_is_comptime_safe(defs, p, visited)),
        Expr::Arith { left, right, .. } => {
            expr_is_comptime_safe(defs, left, visited)
                && expr_is_comptime_safe(defs, right, visited)
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => items
            .iter()
            .all(|it| expr_is_comptime_safe(defs, it, visited)),
        Expr::Index { of, index, .. } => {
            expr_is_comptime_safe(defs, of, visited) && expr_is_comptime_safe(defs, index, visited)
        }
        Expr::Slice { of, from, to, .. } => {
            expr_is_comptime_safe(defs, of, visited)
                && from
                    .as_deref()
                    .is_none_or(|e| expr_is_comptime_safe(defs, e, visited))
                && to
                    .as_deref()
                    .is_none_or(|e| expr_is_comptime_safe(defs, e, visited))
        }
        Expr::Match(m) => {
            expr_is_comptime_safe(defs, &m.of, visited)
                && m.arms
                    .iter()
                    .all(|arm| body_is_comptime_safe(defs, &arm.body, visited))
        }
        Expr::Lambda(l) => body_is_comptime_safe(defs, &l.body, visited),
        Expr::Loop(l) => {
            let range_ok = l.range.as_ref().is_none_or(|r| {
                expr_is_comptime_safe(defs, &r.from, visited)
                    && expr_is_comptime_safe(defs, &r.to, visited)
            });
            let over_ok = l
                .over
                .as_ref()
                .is_none_or(|v| expr_is_comptime_safe(defs, &v.value, visited));
            range_ok && over_ok && body_is_comptime_safe(defs, &l.body, visited)
        }
        Expr::For(f) => body_is_comptime_safe(defs, &f.round.body, visited),
        Expr::Return { value, .. } => value
            .as_deref()
            .is_none_or(|v| expr_is_comptime_safe(defs, v, visited)),
    }
}

impl<'a> Checker<'a> {
    /// Whether `body` already permits `<Alloc>` (either declared on the
    /// enclosing function, allowed by an enclosing `Alloc` handler/extra, or
    /// masked by an unresolved effect name).
    pub(super) fn body_has_alloc(&self, body: &Body<'a>) -> bool {
        let is_top_value = body
            .f
            .is_some_and(|f| crate::parser::value_name(&f.name).is_some());
        !is_top_value
            && (body.listed.iter().any(Effect::is_alloc)
                || body.extra.iter().any(Effect::is_alloc)
                || body.unknown_effect)
    }

    /// Builds the `ComptimeSite` metadata for an expression in `body` whose
    /// `<Alloc>` effect is being discharged by compile-time evaluation.
    pub(super) fn comptime_site(&self, body: &Body<'a>, pos: Pos, what: String) -> ComptimeSite {
        let is_top_value = body
            .f
            .is_some_and(|f| crate::parser::value_name(&f.name).is_some());
        let owner = body.owner();
        let fix = if is_top_value
            || body.default.is_some()
            || body.kept > 0
            || owner.name.starts_with("lambda@")
        {
            None
        } else {
            let alloc = Effect::Named("Alloc".to_string());
            let effects = self.defs.fix_effects(owner, &body.listed, &[alloc]);
            let effects: Vec<&str> = effects.iter().map(|e| e.as_str()).collect();
            Some(format!("write `{}`", written(owner, &effects)))
        };
        ComptimeSite {
            pos,
            what,
            owner_name: owner.name.clone(),
            fix,
        }
    }

    /// Whether a call's arguments, receiver, signature, and result type make
    /// it eligible for compile-time evaluation.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn can_comptime_call(
        &self,
        body: &Body<'a>,
        call: &Call,
        sig: &Signature,
        callee: Option<&Function>,
        gives: &Ty,
        type_args: &[Ty],
        errors_before: usize,
    ) -> bool {
        if self.in_gpu > 0
            || self.errors.len() != errors_before
            || body.default.is_some()
            || body.contract
            || sig.mutable.iter().any(|&m| m)
            || !is_comptime_immutable(self.defs, gives)
            || type_args.iter().any(Ty::has_param)
        {
            return false;
        }
        if let Some(through) = call.through.as_deref()
            && !body.comptime_known.contains(&addr(through))
        {
            return false;
        }
        if !call.args.iter().all(|a| {
            !matches!(a.value, Expr::Lambda(_))
                && !a.given_back
                && body.comptime_known.contains(&addr(&a.value))
        }) {
            return false;
        }
        if let Some(f) = callee
            && !fn_is_comptime_safe(self.defs, f)
        {
            return false;
        }
        true
    }

    /// Finishes checking a call whose signature has only `<Alloc>` (discharging
    /// `<Alloc>` if compile-time-evaluable and the caller lacks `<Alloc>`,
    /// otherwise requiring `<Alloc>`), or marks a pure call as `comptime_known`
    /// when its inputs are known.
    #[allow(clippy::too_many_arguments)]
    pub(super) fn finish_call_comptime(
        &mut self,
        body: &mut Body<'a>,
        call: &Call,
        sig: &Signature,
        callee: Option<&Function>,
        gives: &Ty,
        type_args: &[Ty],
        errors_before: usize,
    ) {
        let is_pure = sig.effects.is_empty();
        let is_alloc_only = !is_pure && sig.effects.iter().all(Effect::is_alloc);
        if !is_pure && !is_alloc_only {
            return;
        }
        let eligible =
            self.can_comptime_call(body, call, sig, callee, gives, type_args, errors_before);
        if is_pure {
            if eligible {
                body.comptime_known.insert(addr(call));
                if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                    self.comptime_known.insert(addr(call));
                }
            }
            return;
        }
        if eligible && !self.body_has_alloc(body) {
            body.comptime_known.insert(addr(call));
            if !matches!(body.numbers, Numbers::Finding(_)) && self.solve.is_none() {
                self.comptime_known.insert(addr(call));
                let site =
                    self.comptime_site(body, call.pos, format!("`{}`", written_name(&call.callee)));
                self.comptime_alloc.insert(addr(call), site);
            }
            return;
        }
        self.needs(
            body,
            &Effect::Named("Alloc".to_string()),
            call.pos,
            &format!("`{}`", written_name(&call.callee)),
        );
    }

    /// Checks every `with device(gpu)` scope in `reached` for GPU-eligibility:
    /// - only fixed-size data (no `List`, `Slice`, `str`, or recursive types),
    ///   directly, transitively in called functions/trait impls, and at concrete
    ///   generic instantiations;
    /// - no indirect runtime function value calls (`value_calls`);
    /// - no non-tail recursion (direct or mutual, via SCC analysis), directly
    ///   or transitively;
    /// - no hidden arenas, effect handlers, or system calls in called functions
    ///   or trait impls.
    pub(super) fn check_gpu_scopes(
        &mut self,
        reached: &[Item],
        unbuilt: &Set<usize>,
        start_at: usize,
    ) {
        let defs = self.defs;
        let mut gpu_templates: Set<Template> = Set::default();
        let mut checked_by_scope: Map<usize, Set<Template>> = Map::default();
        for &item in reached {
            match item {
                Item::Fn(f) if !defs.is_operation(f) => {
                    let t = Template::Free(f);
                    let body = &defs.file.functions[f].body;
                    let scope = &defs.signatures[f].scope;
                    if self.scan_gpu_scopes(
                        body,
                        t,
                        scope,
                        &[],
                        None,
                        unbuilt,
                        &mut checked_by_scope,
                    ) {
                        gpu_templates.insert(t);
                    }
                }
                Item::Impl(i) if !unbuilt.contains(&i) => {
                    if let Some(info) = &defs.impls[i] {
                        for (fi, at) in info.fns.iter().enumerate() {
                            if at.is_some() {
                                let t = Template::Impl(i, fi);
                                let view = defs.view(t);
                                if self.scan_gpu_scopes(
                                    &view.f.body,
                                    t,
                                    view.scope,
                                    &[],
                                    None,
                                    unbuilt,
                                    &mut checked_by_scope,
                                ) {
                                    gpu_templates.insert(t);
                                }
                            }
                        }
                    }
                }
                _ => {}
            }
        }
        if gpu_templates.is_empty() {
            return;
        }
        // Check concrete instantiations of generic functions/impls containing
        // `with device(gpu)` (reachable from non-generic roots) so that
        // `gpu_id(take list)` / `gpu_id("hi")` and bound-trait impls are checked
        // with concrete types.
        let mut roots: Vec<Template> = vec![Template::Free(start_at)];
        for &item in reached {
            if let Item::Fn(f) = item
                && f != start_at
                && !defs.is_operation(f)
                && !of_prelude(defs.file.functions[f].pos)
                && defs.file.functions[f].generics.is_empty()
            {
                roots.push(Template::Free(f));
            }
        }
        let mut seen_inst: Set<(Template, Vec<Ty>)> = Set::default();
        let mut work: Vec<(Template, Vec<Ty>, Option<Pos>)> =
            roots.into_iter().map(|t| (t, Vec::new(), None)).collect();
        while let Some((template, env, inst_pos)) = work.pop() {
            if !seen_inst.insert((template, env.clone())) {
                continue;
            }
            if !env.is_empty() && gpu_templates.contains(&template) {
                let view = defs.view(template);
                self.scan_gpu_scopes(
                    &view.f.body,
                    template,
                    view.scope,
                    &env,
                    inst_pos,
                    unbuilt,
                    &mut checked_by_scope,
                );
            }
            let view = defs.view(template);
            let mut expr_list = Vec::new();
            gpu_stmts_exprs(&view.f.body, &mut expr_list);
            for e in expr_list {
                let Expr::Call(call) = e else {
                    continue;
                };
                if let Some((next_t, next_env)) = self.resolve_gpu_call(call, &env, unbuilt) {
                    if !self.gpu_template_walkable(next_t, unbuilt) {
                        continue;
                    }
                    let next_pos = if next_env.is_empty() {
                        inst_pos
                    } else {
                        Some(inst_pos.unwrap_or(call.pos))
                    };
                    if !seen_inst.contains(&(next_t, next_env.clone())) {
                        work.push((next_t, next_env, next_pos));
                    }
                }
            }
        }
    }

    /// Finds confirmed `with device(gpu)` calls in `stmts` and checks each
    /// scope's body. Returns whether any `with device(gpu)` scope was found.
    #[allow(clippy::too_many_arguments)]
    fn scan_gpu_scopes(
        &mut self,
        stmts: &[Stmt],
        owner: Template,
        scope: &Scope,
        env: &[Ty],
        inst_pos: Option<Pos>,
        unbuilt: &Set<usize>,
        checked_by_scope: &mut Map<usize, Set<Template>>,
    ) -> bool {
        let mut found = false;
        let mut expr_list = Vec::new();
        gpu_stmts_exprs(stmts, &mut expr_list);
        for e in expr_list {
            let Expr::Call(call) = e else {
                continue;
            };
            if self.device_calls.contains(&addr(call)) && call.args.len() == 2 {
                let Expr::Lambda(l) = &call.args[1].value else {
                    continue;
                };
                if !l.params.is_empty() {
                    continue;
                }
                found = true;
                let checked = checked_by_scope.entry(addr(call)).or_default();
                self.check_gpu_body(&l.body, owner, scope, env, inst_pos, unbuilt, checked);
                continue;
            }
            if let Some((callee_t, type_args)) = self.resolve_gpu_call(call, env, unbuilt)
                && self.is_std_gpu_pipeline(callee_t)
            {
                found = true;
                let checked = checked_by_scope.entry(addr(call)).or_default();
                // Check shader interface types V, U, I for fixed-size data.
                for ty in &type_args {
                    if !ty.has_param()
                        && !ty.unknown()
                        && let Some(reason) = dynamic_type_reason(self.defs, ty)
                    {
                        let desc = self.defs.describe(ty, scope);
                        self.errors.push(Error::new(
                            inst_pos.unwrap_or(call.pos),
                            format!(
                                "`gpu.pipeline` allows only fixed-size data, and `{desc}` is not fixed-size ({reason})"
                            ),
                        ));
                    }
                }
                let mut direct_callees: Vec<(Pos, Template, Vec<Ty>)> = Vec::new();
                for arg in &call.args {
                    match &arg.value {
                        Expr::Lambda(l) => {
                            self.check_gpu_body(
                                &l.body, owner, scope, env, inst_pos, unbuilt, checked,
                            );
                        }
                        _ => {
                            if let Some(&g) = self.fn_values.get(&addr(&arg.value)) {
                                direct_callees.push((
                                    arg.value.pos(),
                                    Template::Free(g),
                                    Vec::new(),
                                ));
                            }
                        }
                    }
                }
                if !direct_callees.is_empty() {
                    self.check_gpu_callees(
                        direct_callees,
                        owner,
                        !env.is_empty(),
                        inst_pos,
                        unbuilt,
                        checked,
                    );
                }
                continue;
            }
            if let Some((callee_t, _)) = self.resolve_gpu_call(call, env, unbuilt)
                && self.is_std_gpu_run_or_f16(callee_t)
            {
                found = true;
                let checked = checked_by_scope.entry(addr(call)).or_default();
                if let Some(body_arg) = call.args.get(1) {
                    match &body_arg.value {
                        Expr::Lambda(l) => {
                            self.check_gpu_body(
                                &l.body, owner, scope, env, inst_pos, unbuilt, checked,
                            );
                        }
                        _ => {
                            if let Some(&g) = self.fn_values.get(&addr(&body_arg.value)) {
                                self.check_gpu_callees(
                                    vec![(body_arg.value.pos(), Template::Free(g), Vec::new())],
                                    owner,
                                    !env.is_empty(),
                                    inst_pos,
                                    unbuilt,
                                    checked,
                                );
                            }
                        }
                    }
                }
            }
        }
        found
    }

    fn is_std_gpu_pipeline(&self, t: Template) -> bool {
        matches!(t, Template::Free(f) if {
            let func = &self.defs.file.functions[f];
            written_name(&func.name) == "pipeline"
                && self
                    .defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(func.pos) && label == "std.gpu")
        })
    }

    fn is_std_gpu_run_or_f16(&self, t: Template) -> bool {
        matches!(t, Template::Free(f) if {
            let func = &self.defs.file.functions[f];
            let base = written_name(&func.name);
            let name = base.split('#').next().unwrap_or(base);
            matches!(name, "run" | "run_f16")
                && self
                    .defs
                    .file
                    .modules
                    .iter()
                    .any(|(n, label)| *n == module_of(func.pos) && label == "std.gpu")
        })
    }

    fn gpu_template_walkable(&self, t: Template, unbuilt: &Set<usize>) -> bool {
        match t {
            Template::Free(f) => {
                !self.defs.is_operation(f)
                    && !of_prelude(self.defs.file.functions[f].pos)
                    && !super::code::is_code_fn(self.defs, &self.defs.signatures[f])
            }
            Template::Impl(i, fi) => {
                !unbuilt.contains(&i)
                    && !of_prelude(self.defs.file.impls[i].pos)
                    && self.defs.impls[i]
                        .as_ref()
                        .is_some_and(|info| info.fns.get(fi).and_then(|x| *x).is_some())
            }
            Template::Given(..) => false,
        }
    }

    fn resolve_gpu_call(
        &self,
        call: &Call,
        env: &[Ty],
        unbuilt: &Set<usize>,
    ) -> Option<(Template, Vec<Ty>)> {
        let subst_vec = |args: &[Ty]| -> Vec<Ty> {
            if env.is_empty() {
                args.to_vec()
            } else {
                args.iter().map(|t| t.subst(env)).collect()
            }
        };
        if let Some(resolved) = self.resolved_calls.get(&addr(call)) {
            return match resolved {
                ResolvedCall::Direct(t, args) => Some((*t, subst_vec(args))),
                ResolvedCall::BoundTrait(k, fi, types, own) => {
                    let s_types = subst_vec(types);
                    let s_own = subst_vec(own);
                    if s_types.iter().any(|t| t.has_param() || t.unknown())
                        || s_own.iter().any(|t| t.has_param() || t.unknown())
                    {
                        return None;
                    }
                    match self
                        .defs
                        .find(*k, &s_types, &Scope::default(), &mut Vec::new())
                    {
                        Found::Yes(_, traits::By::Impl(i, mut args)) => {
                            let template = Template::Impl(i, *fi);
                            if self.gpu_template_walkable(template, unbuilt) {
                                args.extend(s_own);
                                Some((template, args))
                            } else {
                                None
                            }
                        }
                        _ => None,
                    }
                }
            };
        }
        if let Some(&f) = self.named_calls.get(&addr(call)) {
            return Some((Template::Free(f), Vec::new()));
        }
        if call.qualifier.is_none()
            && let Some(f) = self.defs.function(call.name_pos, &call.callee)
        {
            return Some((Template::Free(f), Vec::new()));
        }
        None
    }

    /// Checks the direct body of a `with device(gpu)` scope and all templates
    /// (free functions and trait impl methods) transitively called from it.
    #[allow(clippy::too_many_arguments)]
    fn check_gpu_body(
        &mut self,
        stmts: &[Stmt],
        owner: Template,
        scope: &Scope,
        env: &[Ty],
        inst_pos: Option<Pos>,
        unbuilt: &Set<usize>,
        checked_in_scope: &mut Set<Template>,
    ) {
        let defs = self.defs;
        let instantiating = !env.is_empty();
        let mut reported_dynamic = false;
        let mut reported_value_call = false;
        let mut direct_callees: Vec<(Pos, Template, Vec<Ty>)> = Vec::new();
        let mut expr_list = Vec::new();
        gpu_stmts_exprs(stmts, &mut expr_list);
        for e in expr_list {
            if !reported_dynamic && let Some(raw_ty) = self.types.get(&addr(e)) {
                let ty = if instantiating {
                    raw_ty.subst(env)
                } else {
                    raw_ty.clone()
                };
                // When checking a concrete instantiation, only report dynamic
                // types that were previously hidden behind a type parameter.
                let newly_dynamic = !instantiating || dynamic_type_reason(defs, raw_ty).is_none();
                if newly_dynamic && let Some(reason) = dynamic_type_reason(defs, &ty) {
                    reported_dynamic = true;
                    let desc = defs.describe(&ty, scope);
                    self.errors.push(Error::new(
                        inst_pos.unwrap_or_else(|| e.pos()),
                        format!(
                            "`with device(gpu)` allows only fixed-size data, and `{desc}` is not fixed-size ({reason})"
                        ),
                    ));
                }
            }
            if let Some(&g) = self.fn_values.get(&addr(e)) {
                direct_callees.push((e.pos(), Template::Free(g), Vec::new()));
            }
            let Expr::Call(call) = e else {
                continue;
            };
            if self.device_calls.contains(&addr(call))
                || is_arena_call(defs, call)
                || is_gpu_cpu_call(defs, call)
            {
                continue;
            }
            if self.value_calls.contains(&addr(call)) {
                if !instantiating && !reported_value_call {
                    reported_value_call = true;
                    self.errors.push(Error::new(
                        call.pos,
                        "`with device(gpu)` cannot call a runtime function value",
                    ));
                }
                continue;
            }
            if let Some((callee_t, callee_env)) = self.resolve_gpu_call(call, env, unbuilt) {
                if matches!(callee_t, Template::Free(f) if super::code::is_code_fn(defs, &defs.signatures[f]))
                {
                    continue;
                }
                direct_callees.push((call.pos, callee_t, callee_env));
                let mut default_calls = Vec::new();
                defs.defaults_called(call, &mut Vec::new(), &mut default_calls, &mut Vec::new());
                for dc in default_calls {
                    if let Some((dt, denv)) = self.resolve_gpu_call(dc, env, unbuilt) {
                        direct_callees.push((call.pos, dt, denv));
                    }
                }
            }
        }

        self.check_gpu_callees(
            direct_callees,
            owner,
            instantiating,
            inst_pos,
            unbuilt,
            checked_in_scope,
        );
    }

    /// Walks all templates transitively reachable from `direct_callees` and
    /// enforces GPU device rules (fixed-size data, no effects/I/O/handlers,
    /// tail-recursion only).
    fn check_gpu_callees(
        &mut self,
        direct_callees: Vec<(Pos, Template, Vec<Ty>)>,
        owner: Template,
        instantiating: bool,
        inst_pos: Option<Pos>,
        unbuilt: &Set<usize>,
        checked_in_scope: &mut Set<Template>,
    ) {
        let defs = self.defs;
        // Build the complete reachable Template call graph from `direct_callees`
        // for SCC-based recursion checking and check every reachable template
        // for dynamic types, value calls, arenas, handlers, and system calls.
        let mut graph_edges: Map<Template, Vec<(Pos, Template)>> = Map::default();
        let mut origin: Map<Template, (Pos, Template)> = Map::default();
        let mut seen_pairs: Set<(Template, Vec<Ty>)> = Set::default();
        let mut queue: Vec<(Pos, Template, Template, Vec<Ty>)> = Vec::new();
        let mut reported_per_root: Map<(Pos, Template), GpuCalleeReported> = Map::default();

        for (call_pos, callee_t, callee_env) in direct_callees {
            if callee_t == owner {
                if !instantiating {
                    let name = written_name(&defs.view(callee_t).f.name);
                    self.errors.push(Error::new(
                        call_pos,
                        format!(
                            "`with device(gpu)` allows only tail recursion, and `{name}` calls itself non-tail-recursively"
                        ),
                    ));
                }
                continue;
            }
            if !self.gpu_template_walkable(callee_t, unbuilt) {
                continue;
            }
            origin.entry(callee_t).or_insert((call_pos, callee_t));
            if seen_pairs.insert((callee_t, callee_env.clone())) {
                queue.push((call_pos, callee_t, callee_t, callee_env));
            }
        }

        while let Some((call_pos, root, t, t_env)) = queue.pop() {
            let report_pos = inst_pos.unwrap_or(call_pos);
            let check_structural = !instantiating || !checked_in_scope.contains(&t);
            let reported = reported_per_root.entry((call_pos, root)).or_default();
            let view = defs.view(t);
            let func = view.f;
            let via = |target: Template| -> String {
                let root_name = written_name(&defs.view(root).f.name);
                let target_name = written_name(&defs.view(target).f.name);
                if target == root {
                    format!("`{root_name}`")
                } else {
                    format!("`{root_name}` calls `{target_name}`, which")
                }
            };

            // 1. Check parameter and return types of `t` for dynamic data.
            if !reported.dynamic {
                let sig_types: Vec<Ty> = match t {
                    Template::Free(f) => {
                        let sig = &defs.signatures[f];
                        sig.params
                            .iter()
                            .map(|(_, ty)| ty.clone())
                            .chain(std::iter::once(sig.gives.clone()))
                            .collect()
                    }
                    Template::Impl(..) => view
                        .params
                        .iter()
                        .map(|(_, ty)| ty.clone())
                        .chain(std::iter::once(view.gives.clone()))
                        .collect(),
                    Template::Given(..) => Vec::new(),
                };
                for raw_ty in &sig_types {
                    let ty = if t_env.is_empty() {
                        raw_ty.clone()
                    } else {
                        raw_ty.subst(&t_env)
                    };
                    let newly_dynamic =
                        check_structural || dynamic_type_reason(defs, raw_ty).is_none();
                    if newly_dynamic && let Some(reason) = dynamic_type_reason(defs, &ty) {
                        reported.dynamic = true;
                        let desc = defs.describe(&ty, view.scope);
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows only fixed-size data, and {subj} uses `{desc}` ({reason})"
                            ),
                        ));
                        break;
                    }
                }
            }

            // 2. Walk `t`'s body for dynamic types, value calls, arenas,
            // handlers, system calls, and outgoing edges.
            let mut body_exprs = Vec::new();
            gpu_stmts_exprs(&func.body, &mut body_exprs);
            let record_edges = !graph_edges.contains_key(&t);
            let mut edges_for_t: Vec<(Pos, Template)> = Vec::new();
            for e in body_exprs {
                if !reported.dynamic
                    && let Some(raw_ty) = self.types.get(&addr(e))
                {
                    let ty = if t_env.is_empty() {
                        raw_ty.clone()
                    } else {
                        raw_ty.subst(&t_env)
                    };
                    let newly_dynamic =
                        check_structural || dynamic_type_reason(defs, raw_ty).is_none();
                    if newly_dynamic && let Some(reason) = dynamic_type_reason(defs, &ty) {
                        reported.dynamic = true;
                        let desc = defs.describe(&ty, view.scope);
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows only fixed-size data, and {subj} uses `{desc}` ({reason})"
                            ),
                        ));
                    }
                }
                if let Some(&g) = self.fn_values.get(&addr(e)) {
                    let next_t = Template::Free(g);
                    if self.gpu_template_walkable(next_t, unbuilt) {
                        if record_edges {
                            edges_for_t.push((e.pos(), next_t));
                        }
                        origin.entry(next_t).or_insert((call_pos, root));
                        if seen_pairs.insert((next_t, Vec::new())) {
                            queue.push((call_pos, root, next_t, Vec::new()));
                        }
                    }
                }
                let Expr::Call(call) = e else {
                    continue;
                };
                if is_arena_call(defs, call) {
                    if check_structural && !reported.arena {
                        reported.arena = true;
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows no `Alloc` or arena, and {subj} opens an arena"
                            ),
                        ));
                    }
                    continue;
                }
                if is_gpu_cpu_call(defs, call) {
                    if check_structural && !reported.handler {
                        reported.handler = true;
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows no effects or handlers, and {subj} handles `Gpu`"
                            ),
                        ));
                    }
                    continue;
                }
                if call.qualifier.is_none()
                    && defs.effect_def_at(call.name_pos, &call.callee).is_some()
                    && defs.function(call.name_pos, &call.callee).is_none()
                {
                    if check_structural && !reported.handler {
                        reported.handler = true;
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows no effects or handlers, and {subj} handles `{}`",
                                written_name(&call.callee)
                            ),
                        ));
                    }
                    continue;
                }
                if is_kernel(call)
                    || super::frames::kind(call).is_some()
                    || is_ending_call(call, "__eprint")
                    || is_ending_call(call, "__end")
                {
                    if check_structural && !reported.system {
                        reported.system = true;
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` allows no I/O or system calls, and {subj} calls `{}`",
                                written_name(&call.callee)
                            ),
                        ));
                    }
                    continue;
                }
                if self.value_calls.contains(&addr(call)) {
                    if check_structural && !reported.value_call {
                        reported.value_call = true;
                        let subj = via(t);
                        self.errors.push(Error::new(
                            report_pos,
                            format!(
                                "`with device(gpu)` cannot call a runtime function value, and {subj} calls one"
                            ),
                        ));
                    }
                    continue;
                }
                if let Some((next_t, next_env)) = self.resolve_gpu_call(call, &t_env, unbuilt)
                    && self.gpu_template_walkable(next_t, unbuilt)
                {
                    if record_edges {
                        edges_for_t.push((call.pos, next_t));
                    }
                    origin.entry(next_t).or_insert((call_pos, root));
                    if seen_pairs.insert((next_t, next_env.clone())) {
                        queue.push((call_pos, root, next_t, next_env));
                    }
                    let mut default_calls = Vec::new();
                    defs.defaults_called(
                        call,
                        &mut Vec::new(),
                        &mut default_calls,
                        &mut Vec::new(),
                    );
                    for dc in default_calls {
                        if let Some((dt, denv)) = self.resolve_gpu_call(dc, &t_env, unbuilt)
                            && self.gpu_template_walkable(dt, unbuilt)
                        {
                            if record_edges {
                                edges_for_t.push((call.pos, dt));
                            }
                            origin.entry(dt).or_insert((call_pos, root));
                            if seen_pairs.insert((dt, denv.clone())) {
                                queue.push((call_pos, root, dt, denv));
                            }
                        }
                    }
                }
            }
            if record_edges {
                graph_edges.insert(t, edges_for_t);
            }
        }

        // 3. Tarjan's SCC over `graph_edges`: refuse ANY intra-SCC edge that is
        // not in tail position (catches direct and mutual non-tail recursion
        // even when a function has both a tail call and a non-tail call to a peer,
        // and also catches newly-resolved bound-trait impls during instantiation).
        if !graph_edges.is_empty() {
            let scc_id = tarjan_scc(&graph_edges);
            let mut sorted_nodes: Vec<Template> = graph_edges.keys().copied().collect();
            sorted_nodes.sort_by_key(|t| match *t {
                Template::Free(f) => (0usize, f, 0usize),
                Template::Impl(i, fi) => (1, i, fi),
                Template::Given(k, fi) => (2, k, fi),
            });
            for u in sorted_nodes {
                let tails = super::functions_calls_and_lambdas::tail_positions(defs.view(u).f);
                let Some(edges) = graph_edges.get(&u) else {
                    continue;
                };
                for &(edge_pos, v) in edges {
                    if scc_id.get(&u) == scc_id.get(&v) && !tails.contains(&edge_pos) {
                        let newly_discovered = !instantiating
                            || !checked_in_scope.contains(&u)
                            || !checked_in_scope.contains(&v);
                        if !newly_discovered {
                            continue;
                        }
                        let &(call_pos, root) = origin.get(&u).expect("origin recorded");
                        let reported = reported_per_root.entry((call_pos, root)).or_default();
                        if !reported.recursion {
                            reported.recursion = true;
                            let root_name = written_name(&defs.view(root).f.name);
                            let u_name = written_name(&defs.view(u).f.name);
                            let subj = if u == root {
                                format!("`{root_name}`")
                            } else {
                                format!("`{root_name}` calls `{u_name}`, which")
                            };
                            let kind = if u == v {
                                "has a non-tail recursive call"
                            } else {
                                "has non-tail mutual recursion"
                            };
                            self.errors.push(Error::new(
                                inst_pos.unwrap_or(call_pos),
                                format!(
                                    "`with device(gpu)` allows only tail recursion, and {subj} {kind}"
                                ),
                            ));
                        }
                        break;
                    }
                }
            }
            checked_in_scope.extend(graph_edges.keys().copied());
        }
    }
}

/// Resolved target of a checked call (in the caller's generic scope), used by
/// `check_gpu_scopes` to walk free functions, trait impls, `Call` impls, and
/// concrete generic instantiations.
#[derive(Clone, Debug)]
pub(super) enum ResolvedCall {
    Direct(Template, Vec<Ty>),
    BoundTrait(usize, usize, Vec<Ty>, Vec<Ty>),
}

#[derive(Default)]
struct GpuCalleeReported {
    dynamic: bool,
    recursion: bool,
    arena: bool,
    handler: bool,
    system: bool,
    value_call: bool,
}

/// Collects every expression in `stmts`, including the LHS array and index of
/// `Stmt::Assign { at, .. }`, recursing into nested blocks.
fn gpu_stmts_exprs<'a>(stmts: &'a [Stmt], out: &mut Vec<&'a Expr>) {
    for stmt in stmts {
        match stmt {
            Stmt::Define { value, .. } | Stmt::Destructure { value, .. } | Stmt::Expr(value) => {
                gpu_expr_walk(value, out)
            }
            Stmt::Assign { at, value, .. } => {
                if let Some((arr, idx)) = at.as_deref() {
                    gpu_expr_walk(arr, out);
                    gpu_expr_walk(idx, out);
                }
                gpu_expr_walk(value, out);
            }
        }
    }
}

fn gpu_expr_walk<'a>(expr: &'a Expr, out: &mut Vec<&'a Expr>) {
    out.push(expr);
    match expr {
        Expr::Call(call) => {
            if let Some(inner) = &call.through {
                gpu_expr_walk(inner, out);
            }
            for arg in &call.args {
                gpu_expr_walk(&arg.value, out);
            }
        }
        Expr::Field { of, .. } => gpu_expr_walk(of, out),
        Expr::Arith { left, right, .. } => {
            gpu_expr_walk(left, out);
            gpu_expr_walk(right, out);
        }
        Expr::Case { payload, .. } => {
            if let Some(p) = payload {
                gpu_expr_walk(p, out);
            }
        }
        Expr::Match(m) => {
            gpu_expr_walk(&m.of, out);
            for arm in &m.arms {
                gpu_stmts_exprs(&arm.body, out);
            }
        }
        Expr::Tuple { items, .. } | Expr::List { items, .. } => {
            for item in items {
                gpu_expr_walk(item, out);
            }
        }
        Expr::Index { of, index, .. } => {
            gpu_expr_walk(of, out);
            gpu_expr_walk(index, out);
        }
        Expr::Slice { of, from, to, .. } => {
            gpu_expr_walk(of, out);
            for end in [from, to].into_iter().flatten() {
                gpu_expr_walk(end, out);
            }
        }
        Expr::Lambda(l) => gpu_stmts_exprs(&l.body, out),
        Expr::Loop(l) => {
            if let Some(r) = &l.range {
                gpu_expr_walk(&r.from, out);
                gpu_expr_walk(&r.to, out);
            }
            if let Some(o) = &l.over {
                gpu_expr_walk(&o.value, out);
            }
            gpu_stmts_exprs(&l.body, out);
        }
        Expr::For(f) => gpu_stmts_exprs(&f.round.body, out),
        Expr::Interp { parts, .. } => {
            for part in parts {
                if let Part::Expr(e) = part {
                    gpu_expr_walk(e, out);
                }
            }
        }
        Expr::Return { value, .. } => {
            if let Some(v) = value {
                gpu_expr_walk(v, out);
            }
        }
        Expr::Text { .. }
        | Expr::Number { .. }
        | Expr::Float { .. }
        | Expr::Name { .. }
        | Expr::Break { .. }
        | Expr::Hole { .. }
        | Expr::Unbuilt { .. } => {}
    }
}

/// Computes strongly connected component IDs for all nodes in `edges` using
/// Tarjan's algorithm.
fn tarjan_scc(edges: &Map<Template, Vec<(Pos, Template)>>) -> Map<Template, usize> {
    struct State<'a> {
        edges: &'a Map<Template, Vec<(Pos, Template)>>,
        next_index: usize,
        next_scc: usize,
        index: Map<Template, usize>,
        lowlink: Map<Template, usize>,
        on_stack: Set<Template>,
        stack: Vec<Template>,
        scc: Map<Template, usize>,
    }
    fn strongconnect(v: Template, st: &mut State<'_>) {
        let idx = st.next_index;
        st.next_index += 1;
        st.index.insert(v, idx);
        st.lowlink.insert(v, idx);
        st.stack.push(v);
        st.on_stack.insert(v);
        if let Some(outs) = st.edges.get(&v) {
            for &(_, w) in outs {
                if !st.edges.contains_key(&w) {
                    continue;
                }
                if !st.index.contains_key(&w) {
                    strongconnect(w, st);
                    let lw = st.lowlink[&w];
                    let lv = st.lowlink.get_mut(&v).expect("inserted");
                    if lw < *lv {
                        *lv = lw;
                    }
                } else if st.on_stack.contains(&w) {
                    let iw = st.index[&w];
                    let lv = st.lowlink.get_mut(&v).expect("inserted");
                    if iw < *lv {
                        *lv = iw;
                    }
                }
            }
        }
        if st.lowlink[&v] == st.index[&v] {
            let id = st.next_scc;
            st.next_scc += 1;
            while let Some(w) = st.stack.pop() {
                st.on_stack.remove(&w);
                st.scc.insert(w, id);
                if w == v {
                    break;
                }
            }
        }
    }
    let mut st = State {
        edges,
        next_index: 0,
        next_scc: 0,
        index: Map::default(),
        lowlink: Map::default(),
        on_stack: Set::default(),
        stack: Vec::new(),
        scc: Map::default(),
    };
    for &v in edges.keys() {
        if !st.index.contains_key(&v) {
            strongconnect(v, &mut st);
        }
    }
    st.scc
}

/// If `ty` is not fixed-size (holds `List`, `Slice`, `str`, or a recursive
/// struct/enum), returns a short description of why.
fn dynamic_type_reason(defs: &Defs, ty: &Ty) -> Option<&'static str> {
    fn check(defs: &Defs, ty: &Ty, seen: &mut Vec<(usize, bool)>) -> Option<&'static str> {
        if defs.is_proof_ty(ty) {
            return None;
        }
        match ty {
            Ty::List(_) => Some("`List` has a dynamic size"),
            Ty::Slice(_) => Some("`Slice` has a dynamic size"),
            Ty::Text => Some("`str` has a dynamic size"),
            Ty::Int(_)
            | Ty::Float(_)
            | Ty::Unit(_, _)
            | Ty::Nothing
            | Ty::Proof
            | Ty::Param(_)
            | Ty::Fn(_)
            | Ty::Named(_)
            | Ty::Flex(_)
            | Ty::Unknown => None,
            Ty::Array(args, _) | Ty::Matrix(args, _) | Ty::DynArray(args, _) | Ty::Tuple(args) => {
                args.iter().find_map(|t| check(defs, t, seen))
            }
            Ty::Struct(s, args) => {
                if seen.contains(&(*s, true)) {
                    return Some("a recursive type has a dynamic size");
                }
                seen.push((*s, true));
                let found = defs.fields[*s]
                    .iter()
                    .find_map(|f| check(defs, &f.subst(args), seen));
                seen.pop();
                found
            }
            Ty::Enum(e, args) => {
                if seen.contains(&(*e, false)) {
                    return Some("a recursive type has a dynamic size");
                }
                seen.push((*e, false));
                let found = defs.cases[*e]
                    .iter()
                    .find_map(|c| c.as_ref().and_then(|p| check(defs, &p.subst(args), seen)));
                seen.pop();
                found
            }
        }
    }
    check(defs, ty, &mut Vec::new())
}
