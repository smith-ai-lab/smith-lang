//! `project.smith`: the package it names and the tasks it holds, and the
//! program that starts at one of them, whose command line is the task's flags.
//!
//! A task is a public function of `project.smith`, which is read as the module
//! `project`. The program is made as text, a `main` that reads each flag from
//! the words it is started with, and calls the task with what they say. The
//! text is checked and built as any program is, so nothing here knows what a
//! function is called with beyond the flags' types.

use crate::diag::{Error, Pos};
use crate::lexer;
use crate::parser::{self, Bound, Expr, Stmt, Type};
use crate::target::Target;

/// The file `project.smith` is, as errors name it.
const FILE: &str = "project.smith";

/// The names of the commands of `smith`, which no task is named.
const COMMANDS: &[&str] = &[
    "build", "run", "check", "new", "test", "fmt", "vendor", "hole", "find", "deps", "cost",
];

/// The most parameters with a default that a task may have. A task is called
/// once for each choice of which of them are given, so the program grows with
/// two to that power.
const MOST_DEFAULTS: usize = 6;

/// A parameter of a task, which is a flag.
pub struct Flag {
    pub name: String,
    /// The type that is read from the text of the flag: the parameter's type,
    /// or what an `Option` holds.
    value: String,
    optional: bool,
    default: bool,
    boolean: bool,
}

/// A public function of `project.smith`.
pub struct Task {
    pub name: String,
    /// Where the task's name is written in `project.smith`.
    pos: Pos,
    flags: Vec<Flag>,
    /// The `use` lines of the effects the task lists, as they are written.
    imports: Vec<String>,
    effects: Vec<String>,
    gives_result: bool,
}

/// A local package dependency declared in `Package(local: [...])`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LocalDep {
    pub path: String,
    pub alias: Option<String>,
}

/// Metadata extracted from `project.smith` (`package` and/or `workspace`).
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct Manifest {
    pub package: Option<String>,
    pub target: Option<Target>,
    pub local: Vec<LocalDep>,
    pub workspace_members: Option<Vec<String>>,
}

/// What `project.smith` says.
pub struct Read {
    /// The name of the package, when `package` is written.
    pub package: Option<String>,
    /// The default build target of the package, when `target:` is set to a non-`.host` case.
    pub target: Option<Target>,
    /// The text of the module `project`.
    pub module: String,
    pub tasks: Vec<Task>,
}

fn target_cases_list() -> String {
    let mut names = vec!["host"];
    names.extend(Target::ALL.iter().map(|t| t.case_name()));
    names.join(", ")
}

fn is_ctor(callee: &str, expected: &str) -> bool {
    callee == expected
        || callee
            .strip_prefix(expected)
            .is_some_and(|rest| rest == "@std.project")
        || callee
            .strip_suffix(expected)
            .is_some_and(|prefix| prefix.ends_with('.'))
}

fn top_level_value<'a>(file: &'a parser::File, name: &str) -> Option<&'a Expr> {
    let func = file
        .functions
        .iter()
        .find(|f| parser::value_name(&f.name) == Some(name))?;
    match func.body.as_slice() {
        [Stmt::Expr(expr)] => Some(expr),
        [Stmt::Define { value, .. }, Stmt::Expr(_)] => Some(value),
        _ => None,
    }
}

/// Decodes a `Target` enum expression (`.aarch64_none`, `Target.aarch64_none`,
/// or `project.Target.aarch64_none`) into `Ok(None)` for `.host` or `Ok(Some(target))`
/// for a concrete target.
fn decode_target_expr(expr: &Expr) -> Result<Option<Target>, String> {
    let case = match expr {
        Expr::Case {
            name,
            payload: None,
            ..
        } => Some(name.as_str()),
        Expr::Field { of, name, .. } => match of.as_ref() {
            Expr::Name {
                name: enum_name, ..
            } if enum_name == "Target" || enum_name == "Target@std.project" => Some(name.as_str()),
            Expr::Field {
                of: qual,
                name: enum_name,
                ..
            } if matches!(qual.as_ref(), Expr::Name { .. }) && enum_name == "Target" => {
                Some(name.as_str())
            }
            _ => None,
        },
        _ => None,
    };
    let Some(case) = case else {
        return Err(format!(
            "invalid `target` in project.smith; expected a `Target` case: {}",
            target_cases_list()
        ));
    };
    if case == "host" {
        return Ok(None);
    }
    Target::from_case_name(case).map(Some).ok_or_else(|| {
        format!(
            "unknown target `.{case}` in project.smith; the targets are {}",
            target_cases_list()
        )
    })
}

fn decode_local_expr(expr: &Expr) -> Result<LocalDep, String> {
    let Expr::Call(call) = expr else {
        return Err(
            "invalid entry in `local` of project.smith; expected `Local(path: \"...\")`"
                .to_string(),
        );
    };
    if !is_ctor(&call.callee, "Local") {
        return Err(format!(
            "invalid entry `{}` in `local` of project.smith; expected `Local(path: \"...\")`",
            call.callee
        ));
    }
    let mut path: Option<String> = None;
    let mut alias: Option<String> = None;
    for (i, arg) in call.args.iter().enumerate() {
        let arg_name = arg.name.as_ref().map(|(n, _)| n.as_str());
        if arg_name == Some("path") || (arg_name.is_none() && i == 0) {
            let Expr::Text { text, .. } = &arg.value else {
                return Err(
                    "`path` of `Local(...)` in project.smith must be a string literal".to_string(),
                );
            };
            path = Some(String::from_utf8_lossy(text).into_owned());
        } else if arg_name == Some("alias") || (arg_name.is_none() && i == 1) {
            let Expr::Text { text, .. } = &arg.value else {
                return Err(
                    "`alias` of `Local(...)` in project.smith must be a string literal".to_string(),
                );
            };
            let value = String::from_utf8_lossy(text).into_owned();
            if !value.is_empty() {
                alias = Some(value);
            }
        }
    }
    let Some(path) = path.filter(|p| !p.is_empty()) else {
        return Err("`Local(...)` in project.smith requires a non-empty `path:`".to_string());
    };
    Ok(LocalDep { path, alias })
}

fn decode_local_list(expr: &Expr) -> Result<Vec<LocalDep>, String> {
    let Expr::List { items, .. } = expr else {
        return Err("`local` in project.smith must be a list of `Local(...)` entries".to_string());
    };
    items.iter().map(decode_local_expr).collect()
}

fn decode_workspace(file: &parser::File) -> Result<Option<Vec<String>>, String> {
    let Some(value_expr) = top_level_value(file, "workspace") else {
        return Ok(None);
    };
    let Expr::Call(call) = value_expr else {
        return Err("`workspace` in project.smith must be `Workspace(members: [...])`".to_string());
    };
    if !is_ctor(&call.callee, "Workspace") {
        return Err(format!(
            "`workspace` in project.smith must be `Workspace(members: [...])`, found `{}`",
            call.callee
        ));
    }
    let mut members = Vec::new();
    for (i, arg) in call.args.iter().enumerate() {
        let arg_name = arg.name.as_ref().map(|(n, _)| n.as_str());
        if arg_name == Some("members") || (arg_name.is_none() && i == 0) {
            let Expr::List { items, .. } = &arg.value else {
                return Err(
                    "`members` of `Workspace(...)` in project.smith must be a list of paths"
                        .to_string(),
                );
            };
            for item in items {
                let Expr::Text { text, .. } = item else {
                    return Err(
                        "each entry in `Workspace(members: [...])` must be a string literal"
                            .to_string(),
                    );
                };
                let path = String::from_utf8_lossy(text).into_owned();
                if path.is_empty() {
                    return Err("`Workspace(members: [...])` entries cannot be empty".to_string());
                }
                members.push(path);
            }
        }
    }
    Ok(Some(members))
}

/// Extracts `(package_name, target_expr, local_expr)` from a parsed `project.smith` file.
fn package_fields(file: &parser::File) -> (Option<String>, Option<&Expr>, Option<&Expr>) {
    let Some(Expr::Call(call)) = top_level_value(file, "package") else {
        return (None, None, None);
    };
    if !is_ctor(&call.callee, "Package") {
        return (None, None, None);
    }
    let mut name = None;
    let mut target = None;
    let mut local = None;
    for (i, arg) in call.args.iter().enumerate() {
        let arg_name = arg.name.as_ref().map(|(n, _)| n.as_str());
        if arg_name == Some("name") || (arg_name.is_none() && i == 0) {
            if let Expr::Text { text, .. } = &arg.value {
                name = Some(String::from_utf8_lossy(text).into_owned());
            }
        } else if arg_name == Some("target") || (arg_name.is_none() && i == 1) {
            target = Some(&arg.value);
        } else if arg_name == Some("local") || (arg_name.is_none() && i == 2) {
            local = Some(&arg.value);
        }
    }
    (name, target, local)
}

/// Extracts package and workspace metadata from `project.smith`.
pub fn manifest(source: &str) -> Result<Manifest, String> {
    let Ok(tokens) = lexer::lex(source.as_bytes()) else {
        return Ok(Manifest::default());
    };
    let Ok(file) = parser::parse_library(&tokens) else {
        return Ok(Manifest::default());
    };
    let (package, target_expr, local_expr) = package_fields(&file);
    let target = match target_expr {
        Some(expr) => decode_target_expr(expr)?,
        None => None,
    };
    let local = match local_expr {
        Some(expr) => decode_local_list(expr)?,
        None => Vec::new(),
    };
    let workspace_members = decode_workspace(&file)?;
    Ok(Manifest {
        package,
        target,
        local,
        workspace_members,
    })
}

/// The `target` field of `package` in `project.smith`, when set to a non-`.host` `Target` case.
pub fn package_target(source: &str) -> Result<Option<Target>, String> {
    Ok(manifest(source)?.target)
}

/// Reads `project.smith`, or gives the errors in it.
pub fn read(source: &str) -> Result<Read, Vec<Error>> {
    let module = source.to_string();
    let in_file = |errors: Vec<Error>| -> Vec<Error> {
        errors.into_iter().map(|e| e.in_module(FILE)).collect()
    };
    let tokens = lexer::lex(module.as_bytes()).map_err(in_file)?;
    let file = parser::parse_library(&tokens).map_err(in_file)?;
    let (package, target_expr, _) = package_fields(&file);
    let target = target_expr.and_then(|e| decode_target_expr(e).ok().flatten());
    let mut errors = Vec::new();
    let mut tasks = Vec::new();
    for f in file
        .functions
        .iter()
        .filter(|f| file.exports.contains(&f.name) && parser::value_name(&f.name).is_none())
    {
        if COMMANDS.contains(&f.name.as_str()) {
            errors.push(
                Error::new(
                    f.pos,
                    format!(
                        "`{}` is the name of a command of smith, and a task cannot be named so",
                        f.name
                    ),
                )
                .with_fix("give the task another name")
                .in_module(FILE),
            );
            continue;
        }
        let mut flags = Vec::new();
        for p in &f.params {
            match flag(p) {
                Some(flag) => flags.push(flag),
                None => errors.push(
                    Error::new(
                        p.pos,
                        format!(
                            "`{}` of the task `{}` cannot be a flag, which is a text, a whole number, a bool, or an Option of one of them",
                            p.name, f.name
                        ),
                    )
                    .in_module(FILE),
                ),
            }
        }
        let defaults = flags.iter().filter(|f| f.default).count();
        if defaults > MOST_DEFAULTS {
            errors.push(
                Error::new(
                    f.pos,
                    format!(
                        "the task `{}` has more than {MOST_DEFAULTS} parameters with a default",
                        f.name
                    ),
                )
                .in_module(FILE),
            );
        }
        let effects: Vec<String> = f.effects.iter().map(|(e, _)| e.clone()).collect();
        let mut imports = Vec::new();
        let mut qualifiers: Vec<(String, String)> = Vec::new();
        for u in &file.uses {
            let module = u
                .module
                .iter()
                .map(|(n, _)| n.as_str())
                .collect::<Vec<_>>()
                .join(".");
            if !u.listed {
                let (called, _) = u.called();
                qualifiers.push((called.to_string(), module));
                continue;
            }
            if u.alias.is_none() && u.module.len() == 1 && u.module[0].0 == "std" {
                for item in &u.names {
                    let called = item
                        .alias
                        .as_ref()
                        .map_or(item.name.as_str(), |(a, _)| a.as_str());
                    qualifiers.push((called.to_string(), format!("std.{}", item.name)));
                }
                continue;
            }
            let resolved = if u.module.len() == 1 {
                qualifiers
                    .iter()
                    .find(|(q, _)| q == &module)
                    .map_or(module, |(_, target)| target.clone())
            } else {
                module
            };
            if let Some((alias, _)) = &u.alias {
                qualifiers.push((alias.clone(), resolved.clone()));
            }
            let listed: Vec<String> = u
                .names
                .iter()
                .filter(|n| {
                    effects.contains(&n.alias.as_ref().map_or(&n.name, |(a, _)| a).to_string())
                })
                .map(|n| match &n.alias {
                    Some((a, _)) => format!("{} as {a}", n.name),
                    None => n.name.clone(),
                })
                .collect();
            if !listed.is_empty() {
                imports.push(format!("use {resolved} ({})\n", listed.join(", ")));
            }
        }
        tasks.push(Task {
            name: f.name.clone(),
            pos: f.pos,
            flags,
            imports,
            effects,
            gives_result: f.result.as_ref().is_some_and(|t| t.name == "Result"),
        });
    }
    if errors.is_empty() {
        Ok(Read {
            package,
            target,
            module,
            tasks,
        })
    } else {
        Err(errors)
    }
}

/// The type as it is written, when a flag can have it.
fn written(t: &Type) -> Option<String> {
    if t.function || t.statement.is_some() || !t.sizes.is_empty() {
        return None;
    }
    if t.name == parser::RANGE {
        return match &t.range {
            Some((Bound::Number(a), Bound::Number(b))) => Some(format!("{a}..{b}")),
            _ => None,
        };
    }
    let plain = matches!(
        t.name.as_str(),
        "str" | "bool" | "Nat" | "Pos" | "Int" | "Byte"
    ) || (t.name.len() > 1
        && matches!(t.name.as_bytes()[0], b'u' | b'i')
        && t.name[1..].bytes().all(|b| b.is_ascii_digit()));
    (plain && t.args.is_empty()).then(|| t.name.clone())
}

fn flag(p: &parser::Param) -> Option<Flag> {
    let (value, optional) = if p.ty.name == "Option" && p.ty.args.len() == 1 {
        (written(&p.ty.args[0])?, true)
    } else {
        (written(&p.ty)?, false)
    };
    Some(Flag {
        name: p.name.clone(),
        boolean: !optional && value == "bool",
        value,
        optional,
        default: p.default.is_some(),
    })
}

impl Read {
    pub fn task(&self, name: &str) -> Option<&Task> {
        self.tasks.iter().find(|t| t.name == name)
    }
}

impl Task {
    /// Whether the task carries `Diverge`, which is a task that never ends by
    /// itself.
    pub fn diverges(&self) -> bool {
        self.effects.iter().any(|e| e == "Diverge")
    }

    /// The first of the words that is a flag of `smith` the task has no
    /// parameter of the name of, which is written in the place of a flag. A
    /// word that is the value of a flag is not one.
    pub fn flag_of_smith(&self, words: &[std::ffi::OsString]) -> Option<String> {
        let mut words = words.iter().filter_map(|w| w.to_str());
        while let Some(word) = words.next() {
            let Some(name) = word.strip_prefix("--") else {
                continue;
            };
            match self.flags.iter().find(|f| f.name == name) {
                Some(flag) if !flag.boolean => {
                    words.next();
                }
                Some(_) => {}
                None if name == "timings" || name == "watch" => return Some(word.to_string()),
                None => {}
            }
        }
        None
    }

    /// The errors with the ones in the text the compiler writes for the task
    /// given the place of the task's name, which is in `project.smith`, so that
    /// every error shows a line the programmer wrote.
    pub fn placed(&self, errors: Vec<Error>) -> Vec<Error> {
        let mut placed: Vec<Error> = Vec::new();
        for mut e in errors {
            if e.module.is_none() {
                // The effects of the task are listed again by the program the
                // compiler writes, and a name the task does not import is the
                // same missing import, which `project.smith` already says once
                // where the task lists it.
                if e.message.ends_with("this file does not import it") {
                    continue;
                }
                e.pos = self.pos;
                e.module = Some(FILE.to_string());
                e.fix = None;
            }
            if !placed.contains(&e) {
                placed.push(e);
            }
        }
        placed
    }

    /// The program that starts at the task, as the text of a file with a
    /// `main`. It reads the flags from the words it is started with, says the
    /// first thing that is wrong with them and ends with a status that is not
    /// 0, and otherwise calls the task.
    pub fn program(&self) -> String {
        let mut effects = self.effects.clone();
        if !effects.iter().any(|e| e == "Alloc") {
            effects.push("Alloc".to_string());
        }
        let mut t = String::new();
        t.push_str(&format!("use project ({})\n", self.name));
        for import in &self.imports {
            t.push_str(import);
        }
        t.push_str("use std.deserialize (ReadError)\nuse std.text (from_text)\n\n");
        t.push_str(&format!(
            "fn main(args: List[str]) -> Result[(), str] <{}> {{\n",
            effects.join(", ")
        ));
        for k in 0..self.flags.len() {
            t.push_str(&format!("  mut s{k}: Option[str] = .none\n"));
        }
        // Only a flag that takes a value leaves the loop waiting for it.
        let waits = self.flags.iter().any(|f| !f.boolean);
        t.push_str("  mut failure: Option[str] = .none\n");
        if waits {
            t.push_str("  mut waiting = 0\n");
        }
        t.push_str("  loop i in 0..args.size {\n    arg = args[i]\n");
        let mut branches: Vec<String> = Vec::new();
        if waits {
            let mut waiting = String::from("if waiting > 0 {\n");
            for (k, f) in self.flags.iter().enumerate() {
                if !f.boolean {
                    waiting.push_str(&format!(
                        "      if waiting == {} {{ s{k} = .some(arg) }}\n",
                        k + 1
                    ));
                }
            }
            waiting.push_str("      waiting = 0\n    }");
            branches.push(waiting);
        }
        for (k, f) in self.flags.iter().enumerate() {
            let take = if f.boolean {
                format!("s{k} = .some(\"true\")")
            } else {
                format!("waiting = {}", k + 1)
            };
            branches.push(format!(
                "if arg == \"--{name}\" {{\n      match s{k} {{\n        .some(x) {{ {twice} }}\n        .none {{ {take} }}\n      }}\n    }}",
                name = f.name,
                twice = fail(&format!("--{} is given twice", f.name)),
            ));
        }
        let unknown = fail_with("\"{arg} is not a flag of this task\"");
        // With no branch before it, nothing is else.
        branches.push(if branches.is_empty() {
            unknown
        } else {
            format!("{{\n      {unknown}\n    }}")
        });
        t.push_str(&format!("    {}\n  }}\n", branches.join(" else ")));
        for (k, f) in self.flags.iter().enumerate() {
            if !f.boolean {
                t.push_str(&format!(
                    "  if waiting == {} {{ {} }}\n",
                    k + 1,
                    fail(&format!("--{} needs a value", f.name))
                ));
            }
        }
        for (k, f) in self.flags.iter().enumerate() {
            if f.boolean {
                t.push_str(&format!(
                    "  b{k} = match s{k} {{\n    .some(x) {{ true }}\n    .none {{ false }}\n  }}\n"
                ));
                continue;
            }
            let needed = if f.optional || f.default {
                String::new()
            } else {
                fail(&format!("--{} is needed", f.name))
            };
            t.push_str(&format!(
                "  mut v{k}: Option[{ty}] = .none\n  match s{k} {{\n    .some(text) {{\n      g{k}: Result[{ty}, ReadError] = from_text(\"{name}\", text)\n      match g{k} {{\n        .ok(x) {{ v{k} = .some(x) }}\n        .err(e) {{ {bad} }}\n      }}\n    }}\n    .none {{ {needed} }}\n  }}\n",
                ty = f.value,
                name = f.name,
                bad = fail_with(&format!("\"--{}: `{{text}}` is not read as {}\"", f.name, f.value)),
            ));
        }
        t.push_str("  match failure {\n    .some(why) { .err(why) }\n    .none {\n");
        let required: Vec<usize> = (0..self.flags.len())
            .filter(|&k| {
                let f = &self.flags[k];
                !f.boolean && !f.optional && !f.default
            })
            .collect();
        let defaulted: Vec<usize> = (0..self.flags.len())
            .filter(|&k| self.flags[k].default && !self.flags[k].boolean)
            .collect();
        let mut body = String::new();
        self.unwrap(&required, &defaulted, &mut Vec::new(), &mut body);
        t.push_str(&body);
        t.push_str("    }\n  }\n}\n");
        t
    }

    /// Takes each required flag out of its `Option`, then branches on each
    /// flag that has a default, and calls the task at the end of each branch.
    fn unwrap(
        &self,
        required: &[usize],
        defaulted: &[usize],
        given: &mut Vec<usize>,
        out: &mut String,
    ) {
        if let Some((&k, rest)) = required.split_first() {
            out.push_str(&format!(
                "match v{k} {{\n  .none {{ Result.ok(()) }}\n  .some(r{k}) {{\n"
            ));
            given.push(k);
            self.unwrap(rest, defaulted, given, out);
            given.pop();
            out.push_str("  }\n}\n");
        } else if let Some((&k, rest)) = defaulted.split_first() {
            out.push_str(&format!("match v{k} {{\n  .some(r{k}) {{\n"));
            given.push(k);
            self.unwrap(required, rest, given, out);
            given.pop();
            out.push_str("  }\n  .none {\n");
            self.unwrap(required, rest, given, out);
            out.push_str("  }\n}\n");
        } else {
            let mut args = Vec::new();
            for (k, f) in self.flags.iter().enumerate() {
                if f.boolean {
                    args.push(format!("{}: b{k}", f.name));
                } else if f.optional {
                    args.push(format!("{}: v{k}", f.name));
                } else if given.contains(&k) {
                    args.push(format!("{}: r{k}", f.name));
                }
            }
            let call = format!("{}({})", self.name, args.join(", "));
            if self.gives_result {
                out.push_str(&format!(
                    "match {call} {{\n  .ok(done) {{ Result.ok(()) }}\n  .err(e) {{ Result.err(Fmt.fmt(e)) }}\n}}\n"
                ));
            } else {
                out.push_str(&format!("{call}\nResult.ok(())\n"));
            }
        }
    }
}

/// A statement that notes what is wrong, when nothing else is yet.
fn fail(message: &str) -> String {
    fail_with(&format!("\"{message}\""))
}

fn fail_with(message: &str) -> String {
    format!("match failure {{\n .none {{ failure = .some({message}) }}\n .some(f) {{ }}\n }}")
}

/// The effects a system answers, as `provided-effects.md` lists them.
const PROVIDED: &[&str] = &[
    "Console", "Fs", "Net", "Time", "Entropy", "Ui", "Window", "Hardware", "Process", "Alloc",
    "Tasks", "Gpu", "Diverge", "Exec",
];

/// Says of an error in `project.smith` that the task does not list an effect,
/// and that no system answers it, so that the task is known to be one that
/// nothing runs: where a task calls `main` that needs what the task neither
/// lists nor answers.
pub fn explain(errors: Vec<Error>) -> Vec<Error> {
    errors
        .into_iter()
        .map(|mut e| {
            if e.module.as_deref() == Some(FILE)
                && let Some((_, rest)) = e.message.split_once(" needs the `")
                && let Some((effect, tail)) = rest.split_once("` effect, which `")
                && tail.ends_with("` does not declare")
                && !PROVIDED.contains(&effect)
            {
                let task = tail.trim_end_matches("` does not declare");
                e.message = format!(
                    "{}, and nothing in `{task}` answers `{effect}`, which no system provides",
                    e.message
                );
            }
            e
        })
        .collect()
}
