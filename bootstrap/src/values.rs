//! A whole number as a type parameter of a function and of a struct, written
//! `[n: Nat]` or `[n: Pos]`.
//!
//! The number is known when the program is built, so each use of such an item
//! stands for a copy of it with the number written where the name is, and the
//! copy is checked and lowered as the item that is written with the number put
//! in by hand. This is done on the tokens, before the file is parsed: the
//! item is taken out, and for each choice of numbers that the file makes, a
//! copy of its tokens is added, with the name of the item made into one that
//! no source writes, `top#4`, and each name of a parameter made into the
//! number. Each copy has lines of its own, so that nothing the checker keys
//! by place is shared between two copies, and an error found in a copy is put
//! back at the place it has in the item, and says the numbers it was found
//! for.
//!
//! A use that writes the numbers, as `top[4]()` and `Box[10]`, is rewritten
//! here. A use that leaves them out, as `top()` and `Box(at: 1)`, takes them
//! from the type of an argument or from the type the use must give, which only
//! the checker knows, so the checker says which copy such a use is, and the
//! file is expanded and checked again until it says no more.

use std::cell::RefCell;
use std::collections::HashMap;
use std::rc::Rc;
use std::time::Instant;

use crate::check::{Checked, Library, STEP};
use crate::diag::{Error, Pos};
use crate::lexer::{Piece, Tok, Token};
use crate::timings::Timings;

/// How many lines apart two copies are. A file has fewer lines than this.
/// Must be small enough that `(copies.len() + 1) * LINES < STEP (1 << 32)` so
/// synthetic copy line numbers never overflow into the next module's bucket.
const LINES: usize = 1 << 18;

/// How many times the file is expanded again at most, as a use whose numbers
/// come from the copy of another needs one more time for each step.
const ROUNDS: usize = 64;

/// What a whole number parameter is: any `Nat`, or one above zero.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Kind {
    Nat,
    Pos,
}

/// A whole number parameter of an item.
#[derive(Clone, Debug)]
pub(crate) struct Param {
    pub name: String,
    pos: Pos,
    kind: Kind,
    /// The number a use that leaves the parameter out and that nothing settles
    /// gets, written after `=`.
    pub default: Option<u64>,
}

/// A type as it is written in the signature of an item: a name with the types
/// in brackets after it, or an array. A number written there is a name that
/// is empty, which no parameter has.
#[derive(Clone, Debug)]
pub(crate) enum Shape {
    Name(String, Vec<Shape>),
    /// An array, with one size, or a matrix, with a size for each axis: for
    /// each size, its name when it is a name alone, and none when it is a
    /// number or arithmetic, which says no number, and the type of its
    /// elements.
    Array(Vec<Option<String>>, Box<Shape>),
}

/// An `impl[...]` block attached to a value-parameterized struct template in
/// the same file, instantiated alongside each copy of the struct.
struct ImplTemplate {
    tokens: Vec<Token>,
    brackets: (usize, usize),
    type_params: Vec<Vec<Token>>,
}

/// A function or a struct with whole number parameters, as it is written.
pub(crate) struct Template {
    pub name: String,
    /// The file that has the item: 0 for the file that is built, and the place
    /// of the module among those that have items of this kind otherwise.
    pub file: usize,
    is_struct: bool,
    /// Where its name is.
    pos: Pos,
    /// Whether it writes what is not built, which is reported, so that no copy
    /// is made of it and a use of it is said nothing of.
    pub broken: bool,
    pub params: Vec<Param>,
    /// Any type parameters (non-`Nat`/`Pos`) written in the same bracket list,
    /// preserved on each instantiated copy.
    type_params: Vec<Vec<Token>>,
    /// Any `impl[...]` blocks in the same file whose value parameters match
    /// this struct template and whose header names it.
    impls: Vec<ImplTemplate>,
    /// Any `derive Trait for T` items in the same file targeting this struct
    /// template, instantiated alongside each copy of the struct.
    derives: Vec<Vec<Token>>,
    /// For a function, the name of each parameter and the type it is written
    /// with, when that is a name and the types in brackets after it.
    pub inputs: Vec<(String, Option<Shape>)>,
    /// The type the item gives: that of a function's result, or the struct.
    pub gives: Option<Shape>,
    tokens: Vec<Token>,
    /// Where the `[` and the `]` of the parameters are among the tokens.
    brackets: (usize, usize),
}

/// A file the numbers are put into: the one that is built, or a module that
/// has an item with whole number parameters or uses one of another module.
#[derive(Default)]
struct FileState {
    /// The name of the module as a `use` writes it, and none for the file that
    /// is built.
    module: Option<String>,
    /// Its tokens, without the items that have whole number parameters, and
    /// with the lines the lexer gave them.
    base: Vec<Token>,
    /// The items it has, by name.
    templates: HashMap<String, Rc<Template>>,
    /// The names it takes from another file that are items with whole number
    /// parameters there, by the name it gives them: the file, and the name the
    /// item has.
    imports: HashMap<String, (usize, String)>,
    /// The modules it imports as qualifiers (`use std.nn.titans` or `use std.nn as n`),
    /// by qualifier name: the file index of that module.
    qualifiers: HashMap<String, usize>,
    /// What the items that are not built say.
    errors: Vec<Error>,
    /// How many copies of its items the tokens it was last given have, when it
    /// was given any in this round.
    emitted: Option<usize>,
    /// Whether this file's own non-template `base` references a template.
    needed_by_own_base: bool,
}

/// A value-parameter choice in a template instantiation: either a compile-time
/// constant `u64` or a runtime `Nat`/`Pos` parameter passed as a leading
/// function argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
pub(crate) enum CopyArg {
    Const(u64),
    Dyn,
}

/// What the checker inferred for a call site's value parameter: either a
/// compile-time constant `u64` or the name of an immutable runtime binding in
/// scope at the call site.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum CallArg {
    Const(u64),
    Var(String),
}

impl CallArg {
    fn copy_arg(&self) -> CopyArg {
        match self {
            CallArg::Const(n) => CopyArg::Const(*n),
            CallArg::Var(_) => CopyArg::Dyn,
        }
    }
}

#[derive(Default)]
struct State {
    /// The file that is built, and the modules.
    files: Vec<FileState>,
    /// The place of each module that is a file here, by its name.
    modules: HashMap<String, usize>,
    /// The modules that have no item of this kind and use none.
    plain: std::collections::HashSet<String>,
    /// Modules currently being visited during import discovery (for cycle breaking).
    visiting: std::collections::HashSet<String>,
    /// Modules that define templates whose own non-template code does not use any
    /// template, so they are skipped unless an importer actually imports a template
    /// from them.
    unneeded: std::collections::HashSet<String>,
    /// Modules whose own non-template code (or a transitive dependency's
    /// non-template code) references a template, so skipping them on warm runs
    /// would miss loading a required template-using dependency.
    transitive_own_base: std::collections::HashSet<String>,
    /// Memoized names of value-parameterized templates defined directly by each module.
    template_names: HashMap<String, std::collections::HashSet<String>>,
    /// The place of the file that the module with a number among those read
    /// is.
    placed: HashMap<usize, usize>,
    /// The copies made so far, in the order they were first asked for, each by
    /// the file it is in, its template, and its arguments. A copy's place here
    /// says where its lines are, so it never changes.
    copies: Vec<(usize, String, Vec<CopyArg>)>,
    /// What the checker said a name is, by where the name is written: the
    /// file of the template, the template, and the arguments.
    said: HashMap<Pos, (usize, String, Vec<CallArg>)>,
    /// Whether the checker said something it had not said before.
    grew: bool,
}

thread_local! {
    static STATE: RefCell<State> = RefCell::new(State::default());
}

/// The function or struct with whole number parameters that the name is where
/// it is written at `at`: one of the file that holds the place, one that the
/// file takes from another, or a module-qualified name `member@module`.
pub(crate) fn template(name: &str, at: Pos) -> Option<Rc<Template>> {
    STATE.with(|s| {
        let s = s.borrow();
        if let Some((member, module)) = name.split_once('@') {
            let &from = s.modules.get(module)?;
            return s.files[from].templates.get(member).cloned();
        }
        let file = if at.line < STEP {
            0
        } else {
            *s.placed.get(&(at.line / STEP))?
        };
        s.find(file, name)
    })
}

/// The function or struct with whole number parameters that `qual.name` is
/// where it is written at `at`.
pub(crate) fn template_qualified(qual: &str, name: &str, at: Pos) -> Option<Rc<Template>> {
    STATE.with(|s| {
        let s = s.borrow();
        let file = if at.line < STEP {
            0
        } else {
            *s.placed.get(&(at.line / STEP))?
        };
        s.find_qualified(file, qual, name)
    })
}

/// Says that the name written at `at` is the copy of `template` for these
/// arguments (compile-time constants and/or runtime variable names).
pub(crate) fn say_args(at: Pos, template: &Template, args: Vec<CallArg>) {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        if let std::collections::hash_map::Entry::Vacant(slot) = s.said.entry(at) {
            slot.insert((template.file, template.name.clone(), args));
            s.grew = true;
        }
    });
}

/// Whether `values::run` is actively expanding value-parameterized templates
/// (`[n: Nat]` / `[n: Pos]`) on this thread.
pub(crate) fn active() -> bool {
    STATE.with(|s| !s.borrow().files.is_empty())
}

/// Whether the current `values::run` round has already discovered a new copy,
/// meaning this round's check result will be discarded and re-run.
pub(crate) fn grew() -> bool {
    STATE.with(|s| s.borrow().grew)
}

/// The name of the copy of an item for these arguments.
fn copy_name(template: &str, args: &[CopyArg]) -> String {
    let parts: Vec<String> = args
        .iter()
        .map(|a| match a {
            CopyArg::Const(n) => n.to_string(),
            CopyArg::Dyn => "dyn".to_string(),
        })
        .collect();
    format!("{template}#{}", parts.join(","))
}

/// The template and the arguments of the copy a name is, if it is one.
pub(crate) fn copy_of(name: &str) -> Option<(&str, Vec<CopyArg>)> {
    let (template, parts) = name.split_once('#')?;
    let args: Option<Vec<CopyArg>> = parts
        .split(',')
        .map(|part| {
            if part == "dyn" {
                Some(CopyArg::Dyn)
            } else {
                part.parse().ok().map(CopyArg::Const)
            }
        })
        .collect();
    Some((template, args?))
}

/// What the whole number a token is written as is.
fn value_of(text: &str) -> Option<u128> {
    let digits: String = text.chars().filter(|c| *c != '_').collect();
    match digits.get(..2) {
        Some("0x") => u128::from_str_radix(&digits[2..], 16).ok(),
        Some("0b") => u128::from_str_radix(&digits[2..], 2).ok(),
        _ => digits.parse().ok(),
    }
}

/// Failure when evaluating a compile-time `Nat` arithmetic expression in a
/// template value argument.
enum NatExprError {
    DivZero,
    RemZero,
    Overflow,
    NotExpr,
}

/// Evaluates a compile-time whole-number arithmetic expression (`+`, `-`, `*`,
/// `/`, `%`, parentheses, and integer literals) in exact signed `i128`
/// arithmetic.
fn eval_nat_expr(tokens: &[&Token]) -> Result<i128, NatExprError> {
    if tokens.is_empty() {
        return Err(NatExprError::NotExpr);
    }
    let mut at = 0;
    let value = nat_sum(tokens, &mut at)?;
    if at != tokens.len() {
        return Err(NatExprError::NotExpr);
    }
    Ok(value)
}

fn nat_sum(tokens: &[&Token], at: &mut usize) -> Result<i128, NatExprError> {
    let mut value = nat_product(tokens, at)?;
    while let Some(t) = tokens.get(*at) {
        let op = match &t.tok {
            Tok::Punct(op @ ("+" | "-")) => *op,
            _ => break,
        };
        *at += 1;
        let next = nat_product(tokens, at)?;
        value = match op {
            "+" => value.checked_add(next),
            _ => value.checked_sub(next),
        }
        .ok_or(NatExprError::Overflow)?;
    }
    Ok(value)
}

fn nat_product(tokens: &[&Token], at: &mut usize) -> Result<i128, NatExprError> {
    let mut value = nat_atom(tokens, at)?;
    while let Some(t) = tokens.get(*at) {
        let op = match &t.tok {
            Tok::Punct(op @ ("*" | "/" | "%")) => *op,
            _ => break,
        };
        *at += 1;
        let next = nat_atom(tokens, at)?;
        value = match op {
            "*" => value.checked_mul(next).ok_or(NatExprError::Overflow)?,
            "/" => {
                if next == 0 {
                    return Err(NatExprError::DivZero);
                }
                value.checked_div(next).ok_or(NatExprError::Overflow)?
            }
            _ => {
                if next == 0 {
                    return Err(NatExprError::RemZero);
                }
                value.checked_rem(next).ok_or(NatExprError::Overflow)?
            }
        };
    }
    Ok(value)
}

fn nat_atom(tokens: &[&Token], at: &mut usize) -> Result<i128, NatExprError> {
    match tokens.get(*at).map(|t| &t.tok) {
        Some(Tok::Punct("-")) => {
            *at += 1;
            let value = nat_atom(tokens, at)?;
            value.checked_neg().ok_or(NatExprError::Overflow)
        }
        Some(Tok::Number(text)) => {
            *at += 1;
            let raw = value_of(text).ok_or(NatExprError::NotExpr)?;
            i128::try_from(raw).map_err(|_| NatExprError::Overflow)
        }
        Some(Tok::Punct("(")) => {
            *at += 1;
            let value = nat_sum(tokens, at)?;
            if tokens.get(*at).map(|t| &t.tok) != Some(&Tok::Punct(")")) {
                return Err(NatExprError::NotExpr);
            }
            *at += 1;
            Ok(value)
        }
        _ => Err(NatExprError::NotExpr),
    }
}

/// Formats a compile-time `Nat` arithmetic expression for diagnostics.
fn written_nat_expr(tokens: &[&Token]) -> String {
    let mut out = String::new();
    for (idx, t) in tokens.iter().enumerate() {
        match &t.tok {
            Tok::Number(text) => out.push_str(text),
            Tok::Punct(p @ ("(" | ")")) => out.push_str(p),
            Tok::Punct("-")
                if idx == 0
                    || matches!(
                        tokens.get(idx - 1).map(|p| &p.tok),
                        Some(Tok::Punct("(" | "+" | "-" | "*" | "/" | "%"))
                    ) =>
            {
                out.push('-');
            }
            Tok::Punct(p) => {
                out.push(' ');
                out.push_str(p);
                out.push(' ');
            }
            _ => {}
        }
    }
    out
}

fn is_newline(t: &Token) -> bool {
    t.tok == Tok::Newline
}

/// The tokens without the line breaks that stand inside brackets.
fn plain(tokens: &[Token]) -> Vec<&Token> {
    tokens.iter().filter(|t| !is_newline(t)).collect()
}

/// Splits tokens at the commas that are not inside brackets.
fn split_commas<'t>(tokens: &[&'t Token]) -> Vec<Vec<&'t Token>> {
    let mut parts = vec![Vec::new()];
    let mut depth = 0usize;
    for &t in tokens {
        match &t.tok {
            Tok::Punct("(" | "[" | "{") => depth += 1,
            Tok::Punct(")" | "]" | "}") => depth = depth.saturating_sub(1),
            Tok::Punct(",") if depth == 0 => {
                parts.push(Vec::new());
                continue;
            }
            _ => {}
        }
        parts.last_mut().expect("one part").push(t);
    }
    if parts.last().is_some_and(|p| p.is_empty()) {
        parts.pop();
    }
    parts
}

/// The type that tokens write, when it is a name, with the types in brackets
/// after it, and numbers, or an array of one size.
fn shape(tokens: &[&Token]) -> Option<Shape> {
    match tokens {
        [kw, rest @ ..] if matches!(kw.tok, Tok::Keyword("mut" | "take")) => shape(rest),
        [open, ..] if open.tok == Tok::Punct("[") => {
            let close = 1 + tokens[1..]
                .iter()
                .scan(1usize, |depth, t| {
                    match &t.tok {
                        Tok::Punct("(" | "[") => *depth += 1,
                        Tok::Punct(")" | "]") => *depth -= 1,
                        _ => {}
                    }
                    Some(*depth)
                })
                .position(|depth| depth == 0)?;
            let names = (split_commas(&tokens[1..close]).iter())
                .map(|size| match size[..] {
                    [t] => match &t.tok {
                        Tok::Ident(name) => Some(name.clone()),
                        _ => None,
                    },
                    _ => None,
                })
                .collect();
            // An element of a type that says no number, as a range does, is
            // a name that no parameter has.
            let element =
                shape(&tokens[close + 1..]).unwrap_or(Shape::Name(String::new(), Vec::new()));
            Some(Shape::Array(names, Box::new(element)))
        }
        [t] => match &t.tok {
            Tok::Ident(name) => Some(Shape::Name(name.clone(), Vec::new())),
            Tok::Number(_) => Some(Shape::Name(String::new(), Vec::new())),
            _ => None,
        },
        [t, open, inner @ .., close]
            if open.tok == Tok::Punct("[") && close.tok == Tok::Punct("]") =>
        {
            let Tok::Ident(name) = &t.tok else {
                return None;
            };
            let args: Vec<Shape> = split_commas(inner)
                .iter()
                .map(|a| shape(a).unwrap_or(Shape::Name(String::new(), Vec::new())))
                .collect();
            Some(Shape::Name(name.clone(), args))
        }
        _ => None,
    }
}

/// The index of the token that closes the bracket opened at `open`.
fn closing(tokens: &[Token], open: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(open) {
        match &t.tok {
            Tok::Punct("(" | "[" | "{") => depth += 1,
            Tok::Punct(")" | "]" | "}") => {
                depth -= 1;
                if depth == 0 {
                    return Some(i);
                }
            }
            _ => {}
        }
    }
    None
}

/// What an item that starts a file's line says of itself, when it has whole
/// number parameters.
fn template_of(tokens: &[Token], errors: &mut Vec<Error>) -> Option<Template> {
    let mut at = 0;
    if tokens.first()?.tok == Tok::Keyword("pub") {
        at = 1;
    }
    let is_struct = match tokens.get(at)?.tok {
        Tok::Keyword("fn") => false,
        Tok::Keyword("struct") => true,
        _ => return None,
    };
    let Tok::Ident(name) = &tokens.get(at + 1)?.tok else {
        return None;
    };
    let open = at + 2;
    if tokens.get(open)?.tok != Tok::Punct("[") {
        return None;
    }
    let close = closing(tokens, open)?;
    let inside = plain(&tokens[open + 1..close]);
    let mut params: Vec<Param> = Vec::new();
    let mut type_params: Vec<Vec<Token>> = Vec::new();
    let mut broken = false;
    for generic in split_commas(&inside) {
        let (n, kind, rest) = match generic.as_slice() {
            [n, colon, kind, rest @ ..]
                if colon.tok == Tok::Punct(":")
                    && matches!(&n.tok, Tok::Ident(_))
                    && matches!(&kind.tok, Tok::Ident(k) if k == "Nat" || k == "Pos") =>
            {
                (n, kind, rest)
            }
            _ => {
                type_params.push(generic.into_iter().cloned().collect());
                continue;
            }
        };
        let (Tok::Ident(n_name), Tok::Ident(k)) = (&n.tok, &kind.tok) else {
            unreachable!("matched above")
        };
        let kind = if k == "Pos" { Kind::Pos } else { Kind::Nat };
        let pos = tokens[open + 1..close]
            .iter()
            .find(|t| t.tok == Tok::Ident(n_name.clone()))
            .map_or(tokens[open].pos, |t| t.pos);
        let mut default = None;
        match rest {
            [] => {}
            [eq, value] if eq.tok == Tok::Punct("=") => match default_of(n_name, kind, value) {
                Ok(number) => default = Some(number),
                Err(error) => {
                    errors.push(error);
                    broken = true;
                }
            },
            [eq, minus, value]
                if eq.tok == Tok::Punct("=")
                    && minus.tok == Tok::Punct("-")
                    && matches!(&value.tok, Tok::Number(_)) =>
            {
                let Tok::Number(text) = &value.tok else {
                    unreachable!("matched above")
                };
                errors.push(
                    Error::new(
                        minus.pos,
                        format!("`-{text}` is not a `Nat`, which `{n_name}` is"),
                    )
                    .with_fix("write a number that is not below zero"),
                );
                broken = true;
            }
            _ => {
                errors.push(
                    Error::new(
                        rest[0].pos,
                        format!(
                            "the default of `{n_name}` is a whole number that is known when the program is built, so it is written out"
                        ),
                    )
                    .with_fix("write the number, as `= 4`"),
                );
                broken = true;
            }
        }
        if default.is_none()
            && rest.is_empty()
            && let Some(before) = params.iter().find(|q| q.default.is_some())
        {
            errors.push(
                Error::new(
                    pos,
                    format!(
                        "`{n_name}` has no default, and comes after `{}`, which has one",
                        before.name
                    ),
                )
                .with_fix(format!(
                    "give `{n_name}` a default, or write it before `{}`",
                    before.name
                )),
            );
            broken = true;
        }
        params.push(Param {
            name: n_name.clone(),
            pos,
            kind,
            default,
        });
    }
    if params.is_empty() {
        return None;
    }
    let (inputs, gives) = if is_struct {
        let own = params
            .iter()
            .map(|p| Shape::Name(p.name.clone(), Vec::new()))
            .collect();
        (Vec::new(), Some(Shape::Name(name.clone(), own)))
    } else {
        signature(&tokens[close + 1..])
    };
    Some(Template {
        name: name.clone(),
        file: 0,
        is_struct,
        pos: tokens[at + 1].pos,
        broken,
        params,
        type_params,
        impls: Vec::new(),
        derives: Vec::new(),
        inputs,
        gives,
        tokens: tokens.to_vec(),
        brackets: (open, close),
    })
}

/// The number a default is, which its parameter's kind must hold.
fn default_of(name: &str, kind: Kind, value: &Token) -> Result<u64, Error> {
    let Tok::Number(text) = &value.tok else {
        return Err(Error::new(
            value.pos,
            format!(
                "the default of `{name}` is a whole number that is known when the program is built, so it is written out"
            ),
        )
        .with_fix("write the number, as `= 4`"));
    };
    let Some(number) = value_of(text).and_then(|v| u64::try_from(v).ok()) else {
        return Err(Error::new(
            value.pos,
            format!("this does not fit a `Nat`, which `{name}` is"),
        ));
    };
    if kind == Kind::Pos && number == 0 {
        return Err(
            Error::new(value.pos, format!("`0` is not a `Pos`, which `{name}` is"))
                .with_fix("write a number above zero"),
        );
    }
    Ok(number)
}

/// The parameters of a function and the type it gives, as they are written
/// after its name and its parameters in brackets, which `tokens` starts at.
fn signature(tokens: &[Token]) -> (Vec<(String, Option<Shape>)>, Option<Shape>) {
    let mut inputs = Vec::new();
    if tokens.first().map(|t| &t.tok) != Some(&Tok::Punct("(")) {
        return (inputs, None);
    }
    let Some(close) = closing(tokens, 0) else {
        return (inputs, None);
    };
    for part in split_commas(&plain(&tokens[1..close])) {
        let part: Vec<&Token> = part
            .into_iter()
            .filter(|t| t.tok != Tok::Keyword("take"))
            .collect();
        if let [name, colon, ty @ ..] = part.as_slice()
            && let Tok::Ident(name) = &name.tok
            && colon.tok == Tok::Punct(":")
        {
            let end = ty
                .iter()
                .position(|t| t.tok == Tok::Punct("="))
                .unwrap_or(ty.len());
            inputs.push((name.clone(), shape(&ty[..end])));
        } else {
            inputs.push((String::new(), None));
        }
    }
    let mut gives = None;
    if let Some(arrow) = tokens.get(close + 1)
        && arrow.tok == Tok::Punct("->")
    {
        let mut depth = 0usize;
        let mut written = Vec::new();
        for t in &tokens[close + 2..] {
            match &t.tok {
                Tok::Punct("(" | "[") => depth += 1,
                Tok::Punct(")" | "]") => depth = depth.saturating_sub(1),
                Tok::Punct("{" | "<") | Tok::Keyword("requires" | "ensures" | "decreases")
                    if depth == 0 =>
                {
                    break;
                }
                Tok::Newline => continue,
                _ => {}
            }
            written.push(t);
        }
        gives = shape(&written);
    }
    (inputs, gives)
}

/// Where each item of the file starts: a word that begins a line in the first
/// column, after a line break, which is how every item begins.
fn item_starts(tokens: &[Token]) -> Vec<usize> {
    let mut starts = Vec::new();
    for (i, t) in tokens.iter().enumerate() {
        let after_break = i == 0 || tokens[i - 1].tok == Tok::Newline;
        if after_break && t.pos.col == 1 && matches!(t.tok, Tok::Keyword(_) | Tok::Ident(_)) {
            starts.push(i);
        }
    }
    starts
}

/// Writes the numbers where the names of the parameters are, and does the same
/// inside a string that holds expressions. A name after a `.` or before a `:`
/// is a field, a case, or the name of an argument, and is left as it is.
fn put_in(tokens: &mut [Token], params: &[Param], numbers: &[u64]) {
    for i in 0..tokens.len() {
        let after_dot = i > 0 && tokens[i - 1].tok == Tok::Punct(".");
        let before_colon = tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::Punct(":"));
        let number = match &tokens[i].tok {
            Tok::Ident(name) if !after_dot && !before_colon => (params.iter())
                .position(|p| p.name == *name)
                .map(|k| numbers[k]),
            _ => None,
        };
        if let Some(n) = number {
            tokens[i].tok = Tok::Number(n.to_string());
        }
        if let Tok::Interp(pieces) = &mut tokens[i].tok {
            for piece in pieces {
                if let Piece::Expr(inner) = piece {
                    put_in(inner, params, numbers);
                }
            }
        }
    }
}

/// Writes the numbers where the body of a copy gives a parameter to another
/// item in brackets after its name, as `make[limit]` and `Box[limit]` do, or in
/// an arithmetic size expression like `Linear[d, kvh * (d / h)]` or `[d / h]f32`,
/// since what is in those brackets is evaluated at compile time.
fn put_in_brackets(tokens: &mut [Token], params: &[Param], numbers: &[u64]) {
    // Whether each bracket that is open is a type-argument or array-size list
    // (or a grouping parenthesis directly inside one).
    let mut after_name: Vec<bool> = Vec::new();
    for i in 0..tokens.len() {
        match &tokens[i].tok {
            Tok::Punct("[") => {
                let named = i > 0 && matches!(tokens[i - 1].tok, Tok::Ident(_));
                let array_ty = closing(tokens, i).is_some_and(|close| {
                    matches!(
                        tokens.get(close + 1).map(|t| &t.tok),
                        Some(Tok::Ident(_) | Tok::Punct("[" | "("))
                    )
                });
                after_name.push(named || array_ty);
            }
            Tok::Punct("(") => {
                let grouping = after_name.last() == Some(&true)
                    && i > 0
                    && matches!(
                        tokens[i - 1].tok,
                        Tok::Punct("[" | "," | "(" | "+" | "-" | "*" | "/" | "%")
                    );
                after_name.push(grouping);
            }
            Tok::Punct("{") => after_name.push(false),
            Tok::Punct("]" | ")" | "}") => {
                after_name.pop();
            }
            Tok::Ident(name) if after_name.last() == Some(&true) && i > 0 => {
                let before = matches!(
                    tokens[i - 1].tok,
                    Tok::Punct("[" | "," | "(" | "+" | "-" | "*" | "/" | "%")
                );
                let next = matches!(
                    tokens.get(i + 1).map(|t| &t.tok),
                    Some(Tok::Punct("]" | "," | ")" | "+" | "-" | "*" | "/" | "%"))
                );
                if before
                    && next
                    && let Some(k) = params.iter().position(|p| p.name == *name)
                {
                    tokens[i].tok = Tok::Number(numbers[k].to_string());
                }
            }
            Tok::Interp(_) => {}
            _ => {}
        }
        if let Tok::Interp(pieces) = &mut tokens[i].tok {
            for piece in pieces {
                if let Piece::Expr(inner) = piece {
                    put_in_brackets(inner, params, numbers);
                }
            }
        }
    }
}

fn move_lines(tokens: &mut [Token], by: usize) {
    for t in tokens {
        t.pos.line += by;
        if let Tok::Interp(pieces) = &mut t.tok {
            for piece in pieces {
                if let Piece::Expr(inner) = piece {
                    move_lines(inner, by);
                }
            }
        }
    }
}

fn plural(n: usize, thing: &str) -> String {
    if n == 1 {
        format!("{n} {thing}")
    } else {
        format!("{n} {thing}s")
    }
}

impl State {
    /// The copy of the template for the arguments, which is made if it is new.
    fn copy(&mut self, template: &Template, args: &[CopyArg]) -> String {
        let key = (template.file, template.name.clone(), args.to_vec());
        if !self.copies.contains(&key) {
            self.copies.push(key);
        }
        copy_name(&template.name, args)
    }

    /// The copy of the template for compile-time constant numbers.
    fn copy_const(&mut self, template: &Template, numbers: &[u64]) -> String {
        let args: Vec<CopyArg> = numbers.iter().copied().map(CopyArg::Const).collect();
        self.copy(template, &args)
    }

    /// Injects runtime dimension variable arguments right after `(` of a call
    /// to a dynamic template copy (skipping any explicit `[type_args]` first).
    #[allow(clippy::too_many_arguments)]
    fn emit_dyn_call_args(
        &mut self,
        file: usize,
        out: &mut Vec<Token>,
        tokens: &[Token],
        mut i: usize,
        pos: Pos,
        dyn_vars: &[String],
        errors: &mut Vec<Error>,
        needed: &mut Vec<(usize, String)>,
    ) -> usize {
        if dyn_vars.is_empty() {
            return i;
        }
        if tokens.get(i).map(|t| &t.tok) == Some(&Tok::Punct("["))
            && let Some(close) = closing(tokens, i)
        {
            out.push(tokens[i].clone());
            let inner = self.rewrite(file, tokens[i + 1..close].to_vec(), errors, needed);
            out.extend(inner);
            out.push(tokens[close].clone());
            i = close + 1;
        }
        if tokens.get(i).map(|t| &t.tok) == Some(&Tok::Punct("(")) {
            out.push(tokens[i].clone());
            i += 1;
            for (k, var) in dyn_vars.iter().enumerate() {
                if k > 0 {
                    out.push(Token::new(Tok::Punct(","), pos));
                }
                for (j, part) in var.split('.').enumerate() {
                    if j > 0 {
                        out.push(Token::new(Tok::Punct("."), pos));
                    }
                    out.push(Token::new(Tok::Ident(part.to_string()), pos));
                }
            }
            if tokens.get(i).map(|t| &t.tok) != Some(&Tok::Punct(")")) {
                out.push(Token::new(Tok::Punct(","), pos));
            }
        }
        i
    }

    /// The item with whole number parameters that a name is in a file: one it
    /// has, or one it takes from another file.
    fn find(&self, file: usize, name: &str) -> Option<Rc<Template>> {
        let file = self.files.get(file)?;
        if let Some(template) = file.templates.get(name) {
            return Some(template.clone());
        }
        let (from, original) = file.imports.get(name)?;
        self.files[*from].templates.get(original).cloned()
    }

    /// The item with whole number parameters that `qual.name` is in a file.
    fn find_qualified(&self, file: usize, qual: &str, name: &str) -> Option<Rc<Template>> {
        let file = self.files.get(file)?;
        let &from = file.qualifiers.get(qual)?;
        self.files[from].templates.get(name).cloned()
    }

    /// Rewrites the uses of templates among the tokens: those that say where
    /// the checker said what a name is, and those that write the numbers.
    fn rewrite(
        &mut self,
        file: usize,
        tokens: Vec<Token>,
        errors: &mut Vec<Error>,
        needed: &mut Vec<(usize, String)>,
    ) -> Vec<Token> {
        let mut out = Vec::with_capacity(tokens.len());
        let mut i = 0;
        while i < tokens.len() {
            let t = &tokens[i];
            if let Tok::Interp(pieces) = &t.tok {
                let pieces = pieces
                    .iter()
                    .map(|piece| match piece {
                        Piece::Expr(inner) => {
                            Piece::Expr(self.rewrite(file, inner.clone(), errors, needed))
                        }
                        text => text.clone(),
                    })
                    .collect();
                out.push(Token::new(Tok::Interp(pieces), t.pos));
                i += 1;
                continue;
            }
            let Tok::Ident(name) = &t.tok else {
                out.push(t.clone());
                i += 1;
                continue;
            };
            if tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::Punct("."))
                && let Some(Tok::Ident(member)) = tokens.get(i + 2).map(|t| &t.tok)
                && let Some(template) = self.find_qualified(file, name, member)
            {
                let member_pos = tokens[i + 2].pos;
                if let Some((from, of, args)) = self.said.get(&member_pos).cloned() {
                    let copy_args: Vec<CopyArg> = args.iter().map(CallArg::copy_arg).collect();
                    let dyn_vars: Vec<String> = args
                        .iter()
                        .filter_map(|a| match a {
                            CallArg::Var(v) => Some(v.clone()),
                            CallArg::Const(_) => None,
                        })
                        .collect();
                    if let Some(tpl) = self.files[from].templates.get(&of).cloned()
                        && self.allowed(&tpl, &copy_args, member_pos, errors)
                    {
                        let copy = self.copy(&tpl, &copy_args);
                        if tpl.file != file {
                            needed.push((tpl.file, copy.clone()));
                        }
                        out.push(t.clone());
                        out.push(tokens[i + 1].clone());
                        out.push(Token::new(Tok::Ident(copy), member_pos));
                        i = self.emit_dyn_call_args(
                            file,
                            &mut out,
                            &tokens,
                            i + 3,
                            member_pos,
                            &dyn_vars,
                            errors,
                            needed,
                        );
                        continue;
                    }
                } else if template.is_struct
                    && !template.broken
                    && template.params.iter().all(|p| p.default.is_some())
                    && i > 0
                    && matches!(tokens[i - 1].tok, Tok::Punct(":" | "->" | "[" | ","))
                    && !matches!(
                        tokens.get(i + 3).map(|t| &t.tok),
                        Some(Tok::Punct("(" | "[" | "."))
                    )
                {
                    let numbers: Vec<u64> =
                        template.params.iter().filter_map(|p| p.default).collect();
                    let copy = self.copy_const(&template, &numbers);
                    if template.file != file {
                        needed.push((template.file, copy.clone()));
                    }
                    out.push(t.clone());
                    out.push(tokens[i + 1].clone());
                    out.push(Token::new(Tok::Ident(copy), member_pos));
                    i += 3;
                    continue;
                } else if tokens.get(i + 3).map(|t| &t.tok) == Some(&Tok::Punct("["))
                    && let Some(close) = closing(&tokens, i + 3)
                {
                    out.push(t.clone());
                    out.push(tokens[i + 1].clone());
                    if template.broken {
                        out.push(tokens[i + 2].clone());
                    } else if let Some((numbers, rest_types)) =
                        self.written(&template, &tokens[i + 2..=close], errors)
                    {
                        let copy = self.copy_const(&template, &numbers);
                        if template.file != file {
                            needed.push((template.file, copy.clone()));
                        }
                        out.push(Token::new(Tok::Ident(copy), member_pos));
                        if !rest_types.is_empty() {
                            out.push(tokens[i + 3].clone());
                            for (ti, ty_toks) in rest_types.iter().enumerate() {
                                if ti > 0 {
                                    out.push(Token::new(Tok::Punct(","), tokens[i + 3].pos));
                                }
                                let rewritten = self.rewrite(file, ty_toks.clone(), errors, needed);
                                out.extend(rewritten);
                            }
                            out.push(tokens[close].clone());
                        }
                    } else {
                        out.push(tokens[i + 2].clone());
                    }
                    i = close + 1;
                    continue;
                }
            }
            if let Some((from, of, args)) = self.said.get(&t.pos).cloned() {
                let copy_args: Vec<CopyArg> = args.iter().map(CallArg::copy_arg).collect();
                let dyn_vars: Vec<String> = args
                    .iter()
                    .filter_map(|a| match a {
                        CallArg::Var(v) => Some(v.clone()),
                        CallArg::Const(_) => None,
                    })
                    .collect();
                if let Some(template) = self.files[from].templates.get(&of).cloned()
                    && self.allowed(&template, &copy_args, t.pos, errors)
                {
                    let name = self.copy(&template, &copy_args);
                    if template.file != file {
                        needed.push((template.file, name.clone()));
                    }
                    out.push(Token::new(Tok::Ident(name), t.pos));
                    i = self.emit_dyn_call_args(
                        file,
                        &mut out,
                        &tokens,
                        i + 1,
                        t.pos,
                        &dyn_vars,
                        errors,
                        needed,
                    );
                    continue;
                }
            } else if let Some(template) = self.find(file, name)
                && template.is_struct
                && !template.broken
                && template.params.iter().all(|p| p.default.is_some())
                && i > 0
                && matches!(tokens[i - 1].tok, Tok::Punct(":" | "->" | "[" | ","))
                && !matches!(
                    tokens.get(i + 1).map(|t| &t.tok),
                    Some(Tok::Punct("(" | "[" | "."))
                )
            {
                // A type written with every number left out is the one that
                // writes the defaults.
                let numbers: Vec<u64> = template.params.iter().filter_map(|p| p.default).collect();
                let name = self.copy_const(&template, &numbers);
                if template.file != file {
                    needed.push((template.file, name.clone()));
                }
                out.push(Token::new(Tok::Ident(name), t.pos));
                i += 1;
                continue;
            } else if let Some(template) = self.find(file, name)
                && tokens.get(i + 1).map(|t| &t.tok) == Some(&Tok::Punct("["))
                && let Some(close) = closing(&tokens, i + 1)
            {
                if template.broken {
                    out.push(t.clone());
                } else if let Some((numbers, rest_types)) =
                    self.written(&template, &tokens[i..=close], errors)
                {
                    let name = self.copy_const(&template, &numbers);
                    if template.file != file {
                        needed.push((template.file, name.clone()));
                    }
                    out.push(Token::new(Tok::Ident(name), t.pos));
                    if !rest_types.is_empty() {
                        out.push(tokens[i + 1].clone());
                        for (ti, ty_toks) in rest_types.iter().enumerate() {
                            if ti > 0 {
                                out.push(Token::new(Tok::Punct(","), tokens[i + 1].pos));
                            }
                            let rewritten = self.rewrite(file, ty_toks.clone(), errors, needed);
                            out.extend(rewritten);
                        }
                        out.push(tokens[close].clone());
                    }
                } else {
                    out.push(t.clone());
                }
                i = close + 1;
                continue;
            }
            out.push(t.clone());
            i += 1;
        }
        out
    }

    /// Whether the arguments suit the template, which is reported if they do not.
    fn allowed(
        &self,
        template: &Template,
        args: &[CopyArg],
        at: Pos,
        errors: &mut Vec<Error>,
    ) -> bool {
        for (p, a) in template.params.iter().zip(args) {
            if let CopyArg::Const(0) = a
                && p.kind == Kind::Pos
            {
                errors.push(
                    Error::new(
                        at,
                        format!(
                            "`0` is not a `Pos`, which `{}` of `{}` is",
                            p.name, template.name
                        ),
                    )
                    .with_fix("write a number above zero"),
                );
                return false;
            }
        }
        true
    }

    /// The numbers a use writes: `top[4]`, or `Grid[3, 4]`, which are the
    /// tokens from the name to the bracket that closes the numbers, together
    /// with any trailing type arguments when the template also has type parameters.
    fn written(
        &self,
        template: &Template,
        tokens: &[Token],
        errors: &mut Vec<Error>,
    ) -> Option<(Vec<u64>, Vec<Vec<Token>>)> {
        let at = tokens[0].pos;
        let inside = plain(&tokens[2..tokens.len() - 1]);
        let all_given = split_commas(&inside);
        let (given, rest_types): (Vec<Vec<&Token>>, Vec<Vec<Token>>) =
            if !template.type_params.is_empty()
                && all_given.len() == template.params.len() + template.type_params.len()
            {
                let (vals, tys) = all_given.split_at(template.params.len());
                (
                    vals.to_vec(),
                    tys.iter()
                        .map(|g| g.iter().map(|t| (*t).clone()).collect())
                        .collect(),
                )
            } else {
                (all_given, Vec::new())
            };
        let required = template
            .params
            .iter()
            .filter(|p| p.default.is_none())
            .count();
        if given.len() < required || given.len() > template.params.len() {
            let takes = if required == template.params.len() {
                plural(required, "whole number")
            } else {
                format!(
                    "{required} to {}",
                    plural(template.params.len(), "whole number")
                )
            };
            errors.push(
                Error::new(
                    at,
                    format!(
                        "`{}` takes {takes}, and {} written",
                        template.name,
                        given.len()
                    ),
                )
                .with_fix(format!(
                    "write {}",
                    template
                        .params
                        .iter()
                        .map(|p| format!("a value for `{}`", p.name))
                        .collect::<Vec<_>>()
                        .join(" and ")
                )),
            );
            return None;
        }
        let mut numbers = Vec::new();
        for (p, g) in template.params.iter().zip(&given) {
            if let [minus, t] = g.as_slice()
                && minus.tok == Tok::Punct("-")
                && let Tok::Number(text) = &t.tok
            {
                errors.push(
                    Error::new(
                        minus.pos,
                        format!(
                            "`-{text}` is not a `Nat`, which `{}` of `{}` is",
                            p.name, template.name
                        ),
                    )
                    .with_fix("write a number that is not below zero"),
                );
                return None;
            }
            let pos = g.first().map_or(at, |t| t.pos);
            let value = match eval_nat_expr(g) {
                Ok(value) if value < 0 => {
                    let expr = written_nat_expr(g);
                    errors.push(
                        Error::new(
                            pos,
                            format!(
                                "`{expr}` is {value}, which is below zero and not a `Nat`, which `{}` of `{}` is",
                                p.name, template.name
                            ),
                        )
                        .with_fix("write a number or expression that is not below zero"),
                    );
                    return None;
                }
                Ok(value) => match u64::try_from(value) {
                    Ok(v) => v,
                    Err(_) => {
                        errors.push(Error::new(
                            pos,
                            format!(
                                "this does not fit a `Nat`, which `{}` of `{}` is",
                                p.name, template.name
                            ),
                        ));
                        return None;
                    }
                },
                Err(NatExprError::DivZero) => {
                    let expr = written_nat_expr(g);
                    errors.push(Error::new(
                        pos,
                        format!(
                            "division by zero in `{expr}` for `{}` of `{}`",
                            p.name, template.name
                        ),
                    ));
                    return None;
                }
                Err(NatExprError::RemZero) => {
                    let expr = written_nat_expr(g);
                    errors.push(Error::new(
                        pos,
                        format!(
                            "remainder by zero in `{expr}` for `{}` of `{}`",
                            p.name, template.name
                        ),
                    ));
                    return None;
                }
                Err(NatExprError::Overflow) => {
                    errors.push(Error::new(
                        pos,
                        format!(
                            "this does not fit a `Nat`, which `{}` of `{}` is",
                            p.name, template.name
                        ),
                    ));
                    return None;
                }
                Err(NatExprError::NotExpr) => {
                    errors.push(
                        Error::new(
                            pos,
                            format!(
                                "`{}` of `{}` is a whole number that is known when the program is built, so it is written out",
                                p.name, template.name
                            ),
                        )
                        .with_fix(format!("write the number, as `{}[4]`", template.name)),
                    );
                    return None;
                }
            };
            numbers.push(value);
        }
        // What a use leaves out is its default.
        for p in &template.params[numbers.len()..] {
            numbers.push(
                p.default
                    .expect("a parameter after those written has a default"),
            );
        }
        let allowed = template
            .params
            .iter()
            .zip(&numbers)
            .zip(&given)
            .all(|((p, n), g)| {
                p.kind != Kind::Pos || *n != 0 || {
                    errors.push(
                        Error::new(
                            g[0].pos,
                            format!(
                                "`0` is not a `Pos`, which `{}` of `{}` is",
                                p.name, template.name
                            ),
                        )
                        .with_fix("write a number above zero"),
                    );
                    false
                }
            });
        allowed.then_some((numbers, rest_types))
    }

    /// The tokens of the copy of a template for some numbers, with lines of its
    /// own. A struct has each number written where its name is. A function has
    /// it so in what it says of itself, and in its body the name stands, as a
    /// `Nat` that the body defines first, so that it is a value there and not a
    /// number written out.
    fn made(&self, id: usize) -> Vec<Token> {
        let (from, name, copy_args) = &self.copies[id];
        let template = &self.files[*from].templates[name];
        let (open, close) = template.brackets;
        let mut tokens: Vec<Token> = template.tokens[..open].to_vec();
        if !template.type_params.is_empty() {
            tokens.push(template.tokens[open].clone());
            for (i, tp) in template.type_params.iter().enumerate() {
                if i > 0 {
                    tokens.push(Token::new(Tok::Punct(","), template.tokens[open].pos));
                }
                tokens.extend(tp.iter().cloned());
            }
            tokens.push(template.tokens[close].clone());
        }
        tokens.extend(template.tokens[close + 1..].iter().cloned());
        let name_at = tokens
            .iter()
            .position(|t| t.tok == Tok::Ident(template.name.clone()))
            .expect("the item is named");
        tokens[name_at].tok = Tok::Ident(copy_name(name, copy_args));
        let mut const_params = Vec::new();
        let mut const_numbers = Vec::new();
        let mut dyn_params = Vec::new();
        for (p, arg) in template.params.iter().zip(copy_args) {
            match arg {
                CopyArg::Const(n) => {
                    const_params.push(p.clone());
                    const_numbers.push(*n);
                }
                CopyArg::Dyn => dyn_params.push(p),
            }
        }
        // For runtime-dimensioned copies of a function, prepend each runtime
        // `Nat`/`Pos` parameter as a leading parameter in `(...)`.
        if !dyn_params.is_empty() && !template.is_struct {
            let mut paren = name_at + 1;
            if tokens.get(paren).map(|t| &t.tok) == Some(&Tok::Punct("["))
                && let Some(c) = closing(&tokens, paren)
            {
                paren = c + 1;
            }
            if tokens.get(paren).map(|t| &t.tok) == Some(&Tok::Punct("(")) {
                let mut injected = Vec::new();
                for (k, p) in dyn_params.iter().enumerate() {
                    if k > 0 {
                        injected.push(Token::new(Tok::Punct(","), p.pos));
                    }
                    injected.push(Token::new(Tok::Ident(p.name.clone()), p.pos));
                    injected.push(Token::new(Tok::Punct(":"), p.pos));
                    match p.kind {
                        Kind::Nat => injected.push(Token::new(Tok::Ident("Nat".into()), p.pos)),
                        Kind::Pos => injected.extend([
                            Token::new(Tok::Number("1".into()), p.pos),
                            Token::new(Tok::Punct(".."), p.pos),
                            Token::new(Tok::Number("18446744073709551616".into()), p.pos),
                        ]),
                    }
                }
                if tokens.get(paren + 1).map(|t| &t.tok) != Some(&Tok::Punct(")")) {
                    injected.push(Token::new(Tok::Punct(","), tokens[paren].pos));
                }
                tokens.splice(paren + 1..paren + 1, injected);
            }
        }
        let body = if template.is_struct {
            None
        } else {
            body_start(&tokens, name_at + 1)
        };
        let at = body.unwrap_or(tokens.len());
        let (signature, body) = tokens.split_at_mut(at);
        if !const_params.is_empty() {
            put_in(signature, &const_params, &const_numbers);
        }
        let mut tokens = signature.to_vec();
        if let Some((open, rest)) = body.split_first() {
            let mut rest = rest.to_vec();
            if !const_params.is_empty() {
                put_in_brackets(&mut rest, &const_params, &const_numbers);
            }
            let rest = &rest[..];
            tokens.push(open.clone());
            for (p, n) in const_params.iter().zip(&const_numbers) {
                if mentions(rest, &p.name) {
                    tokens.extend(binding(p, *n));
                }
            }
            tokens.extend_from_slice(rest);
        }
        for imp in &template.impls {
            let (iopen, iclose) = imp.brackets;
            let mut itoks: Vec<Token> = imp.tokens[..iopen].to_vec();
            if !imp.type_params.is_empty() {
                itoks.push(imp.tokens[iopen].clone());
                for (i, tp) in imp.type_params.iter().enumerate() {
                    if i > 0 {
                        itoks.push(Token::new(Tok::Punct(","), imp.tokens[iopen].pos));
                    }
                    itoks.extend(tp.iter().cloned());
                }
                itoks.push(imp.tokens[iclose].clone());
            }
            itoks.extend(imp.tokens[iclose + 1..].iter().cloned());
            if !const_params.is_empty() {
                put_in(&mut itoks, &const_params, &const_numbers);
            }
            tokens.push(Token::new(Tok::Newline, imp.tokens[0].pos));
            tokens.extend(itoks);
        }
        for deriv in &template.derives {
            let mut dtoks = deriv.clone();
            if let Some(for_at) = dtoks.iter().position(|t| t.tok == Tok::Keyword("for"))
                && let Some(ty_tok) = dtoks.get_mut(for_at + 1)
                && matches!(ty_tok.tok, Tok::Ident(_))
            {
                ty_tok.tok = Tok::Ident(copy_name(name, copy_args));
            }
            tokens.push(Token::new(Tok::Newline, deriv[0].pos));
            tokens.extend(dtoks);
        }
        move_lines(&mut tokens, (id + 1) * LINES);
        tokens
    }
}

/// Where the `{` that opens the body of a function is, which is the first one
/// outside brackets after its parameters.
fn body_start(tokens: &[Token], from: usize) -> Option<usize> {
    let mut depth = 0usize;
    for (i, t) in tokens.iter().enumerate().skip(from) {
        match &t.tok {
            Tok::Punct("(" | "[") => depth += 1,
            Tok::Punct(")" | "]") => depth = depth.saturating_sub(1),
            Tok::Punct("{") if depth == 0 => return Some(i),
            _ => {}
        }
    }
    None
}

/// Whether the tokens write the name, as a value.
fn mentions(tokens: &[Token], name: &str) -> bool {
    tokens.iter().enumerate().any(|(i, t)| match &t.tok {
        Tok::Ident(n) => {
            n == name
                && !(i > 0 && tokens[i - 1].tok == Tok::Punct("."))
                && tokens.get(i + 1).map(|t| &t.tok) != Some(&Tok::Punct(":"))
        }
        Tok::Interp(pieces) => pieces.iter().any(|piece| match piece {
            Piece::Expr(inner) => mentions(inner, name),
            Piece::Text(_) => false,
        }),
        _ => false,
    })
}

/// The line that defines a parameter in the body of a copy: `n: Nat = 4`, or
/// the range from 1 for a `Pos`, which no file can write by its name yet.
fn binding(p: &Param, number: u64) -> Vec<Token> {
    let at = |tok| Token::new(tok, p.pos);
    let mut tokens = vec![
        at(Tok::Newline),
        at(Tok::Ident(p.name.clone())),
        at(Tok::Punct(":")),
    ];
    match p.kind {
        Kind::Nat => tokens.push(at(Tok::Ident("Nat".into()))),
        Kind::Pos => tokens.extend([
            at(Tok::Number("1".into())),
            at(Tok::Punct("..")),
            at(Tok::Number("18446744073709551616".into())),
        ]),
    }
    tokens.extend([
        at(Tok::Punct("=")),
        at(Tok::Number(number.to_string())),
        at(Tok::Newline),
    ]);
    tokens
}

/// Inspects an `impl[...]` item to see if it has whole-number parameters; if
/// so, returns its value parameter names and the `ImplTemplate`.
fn impl_template_of(tokens: &[Token]) -> Option<(Vec<String>, ImplTemplate)> {
    if tokens.first()?.tok != Tok::Keyword("impl") {
        return None;
    }
    if tokens.get(1)?.tok != Tok::Punct("[") {
        return None;
    }
    let close = closing(tokens, 1)?;
    let inside = plain(&tokens[2..close]);
    let mut val_names = Vec::new();
    let mut type_params = Vec::new();
    for generic in split_commas(&inside) {
        match generic.as_slice() {
            [n, colon, kind]
                if colon.tok == Tok::Punct(":")
                    && matches!(&n.tok, Tok::Ident(_))
                    && matches!(&kind.tok, Tok::Ident(k) if k == "Nat" || k == "Pos") =>
            {
                if let Tok::Ident(name) = &n.tok {
                    val_names.push(name.clone());
                }
            }
            _ => type_params.push(generic.into_iter().cloned().collect()),
        }
    }
    if val_names.is_empty() {
        return None;
    }
    Some((
        val_names,
        ImplTemplate {
            tokens: tokens.to_vec(),
            brackets: (1, close),
            type_params,
        },
    ))
}

/// Takes out of the tokens of the file each item that has whole number
/// parameters, and gives what is left and the items taken out. A file with
/// none is not copied.
fn split(
    tokens: &[Token],
    file: usize,
    errors: &mut Vec<Error>,
) -> Option<(Vec<Token>, Vec<Template>)> {
    let starts = item_starts(tokens);
    let end = tokens.len() - 1;
    let mut found = Vec::new();
    let mut stripped: Vec<(usize, usize)> = Vec::new();
    for (k, &from) in starts.iter().enumerate() {
        let to = starts.get(k + 1).copied().unwrap_or(end);
        if let Some(mut template) = template_of(&tokens[from..to], errors) {
            template.file = file;
            stripped.push((from, to));
            found.push(template);
        }
    }
    if found.is_empty() {
        return None;
    }
    // Attach any `impl[...]` blocks whose value parameters match a struct
    // template in this file and whose header names that struct.
    for (k, &from) in starts.iter().enumerate() {
        let to = starts.get(k + 1).copied().unwrap_or(end);
        let slice = &tokens[from..to];
        if let Some((val_names, imp)) = impl_template_of(slice) {
            let header_end = body_start(slice, imp.brackets.1 + 1).unwrap_or(slice.len());
            let header = &slice[imp.brackets.1 + 1..header_end];
            if let Some(tpl) = found.iter_mut().find(|t| {
                t.is_struct
                    && t.params.len() == val_names.len()
                    && t.params.iter().zip(&val_names).all(|(p, n)| p.name == *n)
                    && mentions(header, &t.name)
            }) {
                tpl.impls.push(imp);
                stripped.push((from, to));
            }
        } else if slice
            .first()
            .is_some_and(|t| matches!(t.tok, Tok::Keyword("derive") | Tok::Keyword("without")))
            && let Some(for_at) = slice.iter().position(|t| t.tok == Tok::Keyword("for"))
            && let Some(Tok::Ident(ty_name)) = slice.get(for_at + 1).map(|t| &t.tok)
            && let Some(tpl) = found.iter_mut().find(|t| t.is_struct && t.name == *ty_name)
        {
            tpl.derives.push(slice.to_vec());
            stripped.push((from, to));
        }
    }
    stripped.sort_by_key(|&(from, _)| from);
    let mut out = Vec::with_capacity(tokens.len());
    let mut copied_to = 0;
    for (from, to) in stripped {
        out.extend_from_slice(&tokens[copied_to..from]);
        copied_to = to;
    }
    out.extend_from_slice(&tokens[copied_to..]);
    Some((out, found))
}

/// The tokens with each place moved by `by` lines.
fn shift(tokens: Vec<Token>, by: usize) -> Vec<Token> {
    let mut tokens = tokens;
    if by > 0 {
        move_lines(&mut tokens, by);
    }
    tokens
}

/// What a `use` line takes: the module it is from, written as it is, and the
/// names it lists, each with the name it is given and where it stands among the
/// tokens.
struct UseLine {
    module: String,
    /// The alias written with `as <name>` on a qualified module import, if any.
    alias: Option<String>,
    /// The `(` that opens the names and the `)` that closes them, if it lists any.
    list: Option<(usize, usize)>,
    /// Each name listed, by the name it is, the name it is given, and the tokens
    /// of the entry from its first to its last.
    names: Vec<(String, String, usize, usize)>,
}

/// The `use` lines at the start of a file, which stand before everything else.
fn use_lines(tokens: &[Token]) -> Vec<UseLine> {
    let mut found = Vec::new();
    let mut i = 0;
    while i < tokens.len() {
        match &tokens[i].tok {
            Tok::Newline => {
                i += 1;
                continue;
            }
            Tok::Keyword("use") => {}
            _ => break,
        }
        i += 1;
        let mut module = String::new();
        while let Some(t) = tokens.get(i) {
            match &t.tok {
                Tok::Ident(name) => module.push_str(name),
                Tok::Punct(".") => module.push('.'),
                _ => break,
            }
            i += 1;
        }
        let mut alias = None;
        if tokens.get(i).map(|t| &t.tok) == Some(&Tok::Keyword("as")) {
            if let Some(Tok::Ident(given)) = tokens.get(i + 1).map(|t| &t.tok) {
                alias = Some(given.clone());
            }
            i += 2;
        }
        let mut list = None;
        let mut names = Vec::new();
        if tokens.get(i).map(|t| &t.tok) == Some(&Tok::Punct("("))
            && let Some(close) = closing(tokens, i)
        {
            list = Some((i, close));
            let mut k = i + 1;
            while k < close {
                if let Tok::Ident(name) = &tokens[k].tok {
                    let start = k;
                    let mut local = name.clone();
                    k += 1;
                    if tokens.get(k).map(|t| &t.tok) == Some(&Tok::Keyword("as"))
                        && let Some(Tok::Ident(given)) = tokens.get(k + 1).map(|t| &t.tok)
                    {
                        local = given.clone();
                        k += 2;
                    }
                    names.push((name.clone(), local, start, k - 1));
                } else {
                    k += 1;
                }
            }
            i = close + 1;
        }
        found.push(UseLine {
            module,
            alias,
            list,
            names,
        });
        while i < tokens.len() && tokens[i].tok != Tok::Newline {
            i += 1;
        }
    }
    found
}

/// Extracts and lexes only the leading `use` declarations of a module's source
/// text, without lexing any items that follow them.
fn leading_use_lines(text: &str) -> Vec<UseLine> {
    let mut prefix = String::new();
    let mut paren_depth: i32 = 0;
    let mut in_use = false;
    for line in text.lines() {
        let trimmed = line.trim();
        if in_use {
            prefix.push_str(line);
            prefix.push('\n');
            paren_depth += paren_delta(line);
            if paren_depth <= 0 {
                paren_depth = 0;
                in_use = false;
            }
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            continue;
        }
        if trimmed.starts_with("use ") || trimmed.starts_with("use\t") {
            prefix.push_str(line);
            prefix.push('\n');
            paren_depth = paren_delta(line);
            in_use = paren_depth > 0;
        } else {
            break;
        }
    }
    if prefix.is_empty() {
        return Vec::new();
    }
    match crate::lexer::lex(prefix.as_bytes()) {
        Ok(tokens) => use_lines(&tokens),
        Err(_) => Vec::new(),
    }
}

fn paren_delta(line: &str) -> i32 {
    let mut delta = 0i32;
    let bytes = line.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'/' && bytes.get(i + 1) == Some(&b'/') {
            break;
        }
        match bytes[i] {
            b'(' => delta += 1,
            b')' => delta -= 1,
            _ => {}
        }
        i += 1;
    }
    delta
}

/// The names of items in `text` that have a whole-number parameter (`: Nat` or
/// `: Pos`): a line starting a `fn` or `struct` whose `[...]` parameter list
/// contains `: Nat` or `: Pos`.
fn defined_template_names(text: &str) -> std::collections::HashSet<String> {
    let mut names = std::collections::HashSet::new();
    for line in text.lines() {
        let line = line.strip_prefix("pub ").unwrap_or(line);
        let Some(rest) = line
            .strip_prefix("fn ")
            .or_else(|| line.strip_prefix("struct "))
        else {
            continue;
        };
        let end = rest
            .find(|c: char| !(c.is_alphanumeric() || c == '_'))
            .unwrap_or(rest.len());
        let Some(inside) = rest[end..].strip_prefix('[') else {
            continue;
        };
        let inside = inside.split(']').next().unwrap_or(inside);
        if inside.contains(": Nat") || inside.contains(": Pos") {
            names.insert(rest[..end].to_string());
        }
    }
    names
}

/// Whether a source writes an item that has a whole number as a parameter.
fn defines_templates(text: &str) -> bool {
    !defined_template_names(text).is_empty()
}

/// Returns the memoized set of template names defined directly by `name`.
fn module_template_names<'a>(
    state: &'a mut State,
    library: &Library,
    name: &str,
) -> &'a std::collections::HashSet<String> {
    if !state.template_names.contains_key(name) {
        let names = if let Some(std_idx) = library.builtin_std_index(name) {
            crate::check::builtin_std_template_names(std_idx)
                .map(String::from)
                .collect()
        } else {
            library
                .source(name)
                .map(|text| defined_template_names(&text))
                .unwrap_or_default()
        };
        state.template_names.insert(name.to_string(), names);
    }
    state.template_names.get(name).expect("just inserted")
}

/// The importing file's body, used to check whether a qualified module import
/// actually mentions any template name defined by that module.
#[derive(Clone, Copy)]
enum Importer<'a> {
    Tokens(&'a [Token]),
    Source(&'a str),
}

impl Importer<'_> {
    fn mentions_any(self, names: &std::collections::HashSet<String>) -> bool {
        if names.is_empty() {
            return false;
        }
        match self {
            Importer::Tokens(tokens) => tokens_mention_any(skip_leading_use_tokens(tokens), names),
            Importer::Source(text) => source_mentions_any(skip_leading_use_source(text), names),
        }
    }
}

fn skip_leading_use_tokens(base: &[Token]) -> &[Token] {
    let mut i = 0;
    while i < base.len() {
        match &base[i].tok {
            Tok::Newline => {
                i += 1;
            }
            Tok::Keyword("use") => {
                let mut depth = 0usize;
                while i < base.len() {
                    match &base[i].tok {
                        Tok::Punct("(") => depth += 1,
                        Tok::Punct(")") => depth = depth.saturating_sub(1),
                        Tok::Newline if depth == 0 => {
                            i += 1;
                            break;
                        }
                        _ => {}
                    }
                    i += 1;
                }
            }
            _ => break,
        }
    }
    &base[i..]
}

fn tokens_mention_any(tokens: &[Token], names: &std::collections::HashSet<String>) -> bool {
    for token in tokens {
        match &token.tok {
            Tok::Ident(id) if names.contains(id) => return true,
            Tok::Interp(pieces)
                if pieces.iter().any(|piece| match piece {
                    Piece::Expr(inner) => tokens_mention_any(inner, names),
                    Piece::Text(_) => false,
                }) =>
            {
                return true;
            }
            _ => {}
        }
    }
    false
}

fn skip_leading_use_source(source: &str) -> &str {
    let mut offset = 0usize;
    let mut paren_depth: i32 = 0;
    let mut in_use = false;
    for line in source.split_inclusive('\n') {
        let trimmed = line.trim();
        if in_use {
            paren_depth += paren_delta(line);
            if paren_depth <= 0 {
                paren_depth = 0;
                in_use = false;
            }
            offset += line.len();
            continue;
        }
        if trimmed.is_empty() || trimmed.starts_with("//") {
            offset += line.len();
            continue;
        }
        if trimmed.starts_with("use ") || trimmed.starts_with("use\t") {
            paren_depth = paren_delta(line);
            in_use = paren_depth > 0;
            offset += line.len();
        } else {
            break;
        }
    }
    &source[offset..]
}

fn source_mentions_any(body: &str, names: &std::collections::HashSet<String>) -> bool {
    let bytes = body.as_bytes();
    let mut i = 0;
    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_alphabetic() || b == b'_' {
            let start = i;
            i += 1;
            while i < bytes.len() && (bytes[i].is_ascii_alphanumeric() || bytes[i] == b'_') {
                i += 1;
            }
            if names.contains(&body[start..i]) {
                return true;
            }
        } else {
            i += 1;
        }
    }
    false
}

/// Visits every `use` line of a file, ensuring any imported module that needs
/// template expansion is loaded into `state`, and returns `(uses_template, dep_needs_own_base)`:
/// - `uses_template`: this file imports at least one value-parameterized template
///   (by listed name, or by module qualifier when the importer mentions a template name).
/// - `dep_needs_own_base`: at least one visited dependency (or its transitive
///   dependencies) has non-template code that references a template.
fn visit_use_lines(
    state: &mut State,
    library: &Library,
    lines: &[UseLine],
    importer: Importer<'_>,
) -> (bool, bool) {
    let mut uses_template = false;
    let mut dep_needs_own_base = false;
    for line in lines {
        if line.list.is_some() && line.alias.is_none() && line.module == "std" {
            for (name, ..) in &line.names {
                let dep = format!("std.{name}");
                let mentions = importer.mentions_any(module_template_names(state, library, &dep));
                let loaded = module_file(state, library, &dep, mentions);
                if mentions && loaded.is_some() {
                    uses_template = true;
                }
                if state.transitive_own_base.contains(&dep) {
                    dep_needs_own_base = true;
                }
            }
        } else if line.list.is_some() && line.alias.is_none() {
            if library.source(&line.module).is_some() {
                let imports_template = {
                    let dep_templates = module_template_names(state, library, &line.module);
                    line.names
                        .iter()
                        .any(|(item_name, ..)| dep_templates.contains(item_name))
                };
                let loaded = module_file(state, library, &line.module, imports_template);
                if imports_template && loaded.is_some() {
                    uses_template = true;
                }
                if state.transitive_own_base.contains(&line.module) {
                    dep_needs_own_base = true;
                }
            } else {
                for (name, ..) in &line.names {
                    let dep = format!("{}.{name}", line.module);
                    let mentions =
                        importer.mentions_any(module_template_names(state, library, &dep));
                    let loaded = module_file(state, library, &dep, mentions);
                    if mentions && loaded.is_some() {
                        uses_template = true;
                    }
                    if state.transitive_own_base.contains(&dep) {
                        dep_needs_own_base = true;
                    }
                }
            }
        } else {
            let imports_template = {
                let dep_templates = module_template_names(state, library, &line.module);
                let listed_hit = line.list.is_some()
                    && line
                        .names
                        .iter()
                        .any(|(item_name, ..)| dep_templates.contains(item_name));
                listed_hit || importer.mentions_any(dep_templates)
            };
            let loaded = module_file(state, library, &line.module, imports_template);
            if imports_template && loaded.is_some() {
                uses_template = true;
            }
            if state.transitive_own_base.contains(&line.module) {
                dep_needs_own_base = true;
            }
        }
    }
    (uses_template, dep_needs_own_base)
}

/// Returns `true` if any non-`use` token in `base` could reference a template
/// defined in `templates`, imported in `imports`, or qualified via `qualifiers`.
fn base_uses_template(
    base: &[Token],
    templates: &HashMap<String, Rc<Template>>,
    imports: &HashMap<String, (usize, String)>,
    qualifiers: &HashMap<String, usize>,
    files: &[FileState],
) -> bool {
    tokens_use_template(
        skip_leading_use_tokens(base),
        templates,
        imports,
        qualifiers,
        files,
    )
}

/// Recursively checks whether any token in `tokens` (including expressions
/// inside interpolated strings) could reference a template defined in
/// `templates`, imported in `imports`, or qualified via `qualifiers`.
fn tokens_use_template(
    tokens: &[Token],
    templates: &HashMap<String, Rc<Template>>,
    imports: &HashMap<String, (usize, String)>,
    qualifiers: &HashMap<String, usize>,
    files: &[FileState],
) -> bool {
    let mut in_without = false;
    for (i, token) in tokens.iter().enumerate() {
        match &token.tok {
            Tok::Newline => {
                in_without = false;
            }
            Tok::Keyword("without") if i == 0 || tokens[i - 1].tok == Tok::Newline => {
                in_without = true;
            }
            _ if in_without => {}
            Tok::Interp(pieces) => {
                if pieces.iter().any(|piece| match piece {
                    Piece::Expr(inner) => {
                        tokens_use_template(inner, templates, imports, qualifiers, files)
                    }
                    Piece::Text(_) => false,
                }) {
                    return true;
                }
            }
            Tok::Ident(id) => {
                if let Some(&from) = qualifiers.get(id)
                    && tokens.get(i + 1).is_some_and(|t| t.tok == Tok::Punct("."))
                    && let Some(Tok::Ident(member)) = tokens.get(i + 2).map(|t| &t.tok)
                    && files[from].templates.contains_key(member)
                {
                    return true;
                }
                if templates.contains_key(id) || imports.contains_key(id) {
                    let after_dot = i > 0 && tokens[i - 1].tok == Tok::Punct(".");
                    let before_dot = tokens.get(i + 1).is_some_and(|t| t.tok == Tok::Punct("."));
                    let before_colon = tokens.get(i + 1).is_some_and(|t| t.tok == Tok::Punct(":"));
                    if !after_dot && !before_dot && !before_colon {
                        return true;
                    }
                }
            }
            _ => {}
        }
    }
    false
}

/// The file of a module that has items with whole number parameters, or uses
/// those of another module, made if it is new, and none for a module that has
/// none and uses none.
fn module_file(
    state: &mut State,
    library: &Library,
    name: &str,
    needed_by_importer: bool,
) -> Option<usize> {
    if let Some(&file) = state.modules.get(name) {
        return Some(file);
    }
    if state.plain.contains(name) || state.visiting.contains(name) {
        return None;
    }
    if !needed_by_importer && state.unneeded.contains(name) {
        return None;
    }
    let cacheable_std = library
        .has_no_std_overrides()
        .then(|| library.builtin_std_index(name))
        .flatten();
    if !needed_by_importer
        && let Some(std_idx) = cacheable_std
        && crate::check::cached_std_base_uses_template(std_idx) == Some(false)
    {
        state.unneeded.insert(name.to_string());
        return None;
    }
    let Some(text) = library.source(name) else {
        state.plain.insert(name.to_string());
        return None;
    };
    let saved_files_len = state.files.len();
    let saved_module_keys: Vec<String> = if !needed_by_importer {
        state.modules.keys().cloned().collect()
    } else {
        Vec::new()
    };
    // Modules that import each other in a ring are refused by the checker, and
    // here the module is taken for one that has nothing until it is done.
    state.visiting.insert(name.to_string());
    let uses = leading_use_lines(&text);
    let (uses_template, dep_needs_own_base) =
        visit_use_lines(state, library, &uses, Importer::Source(&text));
    state.visiting.remove(name);

    let has_own_templates = !module_template_names(state, library, name).is_empty();
    if !uses_template && !has_own_templates {
        if dep_needs_own_base {
            state.transitive_own_base.insert(name.to_string());
        }
        state.plain.insert(name.to_string());
        return None;
    }
    let Ok(tokens) = crate::lexer::lex(text.as_bytes()) else {
        return None;
    };
    let file = state.files.len();
    let mut errors = Vec::new();
    let (base, templates) =
        split(&tokens, file, &mut errors).unwrap_or((tokens.clone(), Vec::new()));
    let templates_map: HashMap<String, Rc<Template>> = templates
        .into_iter()
        .map(|t| (t.name.clone(), Rc::new(t)))
        .collect();
    state.files.push(FileState::default());
    take_imports(state, file, &base);
    let self_uses = base_uses_template(
        &base,
        &templates_map,
        &state.files[file].imports,
        &state.files[file].qualifiers,
        &state.files,
    );
    let transitive_needs = self_uses || dep_needs_own_base;
    if transitive_needs {
        state.transitive_own_base.insert(name.to_string());
    }
    if !needed_by_importer {
        if let Some(std_idx) = cacheable_std {
            crate::check::record_std_base_uses_template(std_idx, transitive_needs);
        }
        if !self_uses {
            state.files.pop();
            let all_speculative = !dep_needs_own_base
                && state.files[saved_files_len..]
                    .iter()
                    .all(|f| !f.needed_by_own_base);
            if all_speculative {
                state.files.truncate(saved_files_len);
                state
                    .modules
                    .retain(|k, _| saved_module_keys.iter().any(|old| old == k));
            }
            state.unneeded.insert(name.to_string());
            return None;
        }
    }
    state.unneeded.remove(name);
    state.modules.insert(name.to_string(), file);
    let at = &mut state.files[file];
    at.module = Some(name.to_string());
    at.base = base;
    at.templates = templates_map;
    at.errors = errors;
    at.needed_by_own_base = self_uses;
    Some(file)
}

/// Records the names a file takes from modules that are items with whole
/// number parameters there, and the qualifiers it imports modules under.
fn take_imports(state: &mut State, file: usize, base: &[Token]) {
    let mut taken = HashMap::new();
    let mut qualifiers = HashMap::new();
    for line in use_lines(base) {
        if line.list.is_none() {
            if let Some(&from) = state.modules.get(&line.module) {
                let qual = line.alias.unwrap_or_else(|| {
                    line.module
                        .rsplit('.')
                        .next()
                        .unwrap_or(&line.module)
                        .to_string()
                });
                qualifiers.insert(qual, from);
            }
            continue;
        }
        if line.module == "std" && line.alias.is_none() {
            for (name, local, ..) in &line.names {
                if let Some(&from) = state.modules.get(&format!("std.{name}")) {
                    qualifiers.insert(local.clone(), from);
                }
            }
            continue;
        }
        let Some(&from) = state.modules.get(&line.module) else {
            continue;
        };
        if let Some(qual) = line.alias {
            qualifiers.insert(qual, from);
        }
        for (name, local, ..) in &line.names {
            if state.files[from].templates.contains_key(name) {
                taken.insert(local.clone(), (from, name.clone()));
            }
        }
    }
    state.files[file].imports = taken;
    state.files[file].qualifiers = qualifiers;
}

impl State {
    /// The tokens of a file for this round: its own, then the copies of its
    /// items that have been asked for, with each use that writes numbers or has
    /// them said made one of a copy, and the `use` lines that take items of other
    /// files taking the copies this file asks of them. `at` is where the lines
    /// of the file are, which is 0 for the file that is built.
    fn file_tokens(&mut self, file: usize, at: usize, errors: &mut Vec<Error>) -> Vec<Token> {
        let base = self.files[file].base.clone();
        let end = base.last().cloned().expect("the end of the file");
        let mut needed = Vec::new();
        let body = shift(base[..base.len() - 1].to_vec(), at);
        let mut tokens = self.rewrite(file, body, errors, &mut needed);
        let mut id = 0;
        while id < self.copies.len() {
            if self.copies[id].0 == file {
                let made = shift(self.made(id), at);
                let made = self.rewrite(file, made, errors, &mut needed);
                tokens.push(Token::new(Tok::Newline, end.pos));
                tokens.extend(made);
            }
            id += 1;
        }
        tokens.push(Token::new(
            end.tok,
            Pos {
                line: end.pos.line + at,
                ..end.pos
            },
        ));
        self.files[file].emitted = Some(self.copies.iter().filter(|c| c.0 == file).count());
        self.take_copies(tokens, &needed)
    }

    /// The tokens with the `use` lines that take items of other files taking the
    /// copies of them that `needed` says, in place of the items.
    fn take_copies(&self, tokens: Vec<Token>, needed: &[(usize, String)]) -> Vec<Token> {
        let mut out = Vec::with_capacity(tokens.len() + needed.len() * 3);
        let mut copied_to = 0;
        for line in use_lines(&tokens) {
            let Some((open, close)) = line.list else {
                continue;
            };
            let from_file = self.modules.get(&line.module).copied();
            let mut new_list: Vec<Token> = Vec::new();
            let mut changed = false;
            for (name, _, first, last) in &line.names {
                // The copies of this item that the file asks of the module, each once.
                let mut copies: Vec<&String> = Vec::new();
                for (f, copy) in needed {
                    if Some(*f) == from_file
                        && copy_of(copy).is_some_and(|(of, _)| of == name)
                        && !copies.contains(&copy)
                    {
                        copies.push(copy);
                    }
                }
                let at = tokens[*first].pos;
                if copies.is_empty() {
                    if !new_list.is_empty() {
                        new_list.push(Token::new(Tok::Punct(","), at));
                    }
                    new_list.extend_from_slice(&tokens[*first..=*last]);
                } else {
                    changed = true;
                    for copy in copies {
                        if !new_list.is_empty() {
                            new_list.push(Token::new(Tok::Punct(","), at));
                        }
                        new_list.push(Token::new(Tok::Ident(copy.clone()), at));
                    }
                }
            }
            if changed {
                out.extend_from_slice(&tokens[copied_to..=open]);
                out.extend(new_list);
                copied_to = close;
            }
        }
        out.extend_from_slice(&tokens[copied_to..]);
        out
    }
}

/// The names of the items with whole number parameters that the module with this
/// name exports, which a file may list in a `use` though no item has that name
/// left in the module, so that a name that is listed and not used is said so as
/// any other is.
pub(crate) fn exported_items(name: &str) -> Vec<String> {
    STATE.with(|s| {
        let s = s.borrow();
        let Some(&file) = s.modules.get(name) else {
            return Vec::new();
        };
        let public = |t: &&Rc<Template>| {
            t.tokens
                .first()
                .is_some_and(|t| t.tok == Tok::Keyword("pub"))
        };
        s.files[file]
            .templates
            .values()
            .filter(public)
            .map(|t| t.name.clone())
            .collect()
    })
}

/// The tokens of a module read by itself, with no program that uses it: the items
/// with whole number parameters are left out, as no copy of them is asked for,
/// and the names they have are those it exports. None when it has none.
pub(crate) fn module_alone(text: &str, at: usize) -> Option<(Vec<Token>, Vec<Error>, Vec<String>)> {
    if !defines_templates(text) {
        return None;
    }
    let tokens = crate::lexer::lex(text.as_bytes()).ok()?;
    let mut errors = Vec::new();
    let (base, templates) = split(&tokens, 0, &mut errors)?;
    let names = templates
        .iter()
        .filter(|t| {
            t.tokens
                .first()
                .is_some_and(|t| t.tok == Tok::Keyword("pub"))
        })
        .map(|t| t.name.clone())
        .collect();
    Some((shift(base, at), errors, names))
}

/// The tokens of the module with this name, as the checker reads it, which is at
/// `at` lines from the start, when the module has items with whole number
/// parameters or uses those of another module, and what is not built in it.
pub(crate) fn module_tokens(name: &str, at: usize) -> Option<(Vec<Token>, Vec<Error>)> {
    STATE.with(|s| {
        let mut s = s.borrow_mut();
        let file = *s.modules.get(name)?;
        s.placed.insert(at / STEP, file);
        let mut errors = s.files[file].errors.clone();
        let tokens = s.file_tokens(file, at, &mut errors);
        Some((tokens, errors))
    })
}

/// Finds the copies the file asks for and checks it with them, again for each
/// thing the checker says about a use that leaves the numbers out, until it
/// says no more. `attempt` checks the tokens of a file, with what the items in
/// it that are not built say, which the checker reports with its other errors.
/// The modules the file takes from are looked for in `library`, and those that
/// have items with whole number parameters get their copies as the file does.
pub(crate) fn run(
    tokens: Vec<Token>,
    library: &Library,
    timings: &mut Timings,
    mut attempt: impl FnMut(Vec<Token>, Vec<Error>, &mut Timings) -> Result<Checked, Vec<Error>>,
) -> Result<Checked, Vec<Error>> {
    let begin = Instant::now();
    let mut pre = Vec::new();
    let split = split(&tokens, 0, &mut pre);
    let mut state = State::default();
    let (base, taken) = match split {
        Some(split) => split,
        None => (tokens.clone(), Vec::new()),
    };
    state.files.push(FileState::default());
    let entry_uses = use_lines(&base);
    visit_use_lines(&mut state, library, &entry_uses, Importer::Tokens(&base));
    if taken.is_empty() && state.modules.is_empty() {
        STATE.with(|s| *s.borrow_mut() = State::default());
        timings.record("prepare", begin.elapsed());
        return attempt(tokens, Vec::new(), timings);
    }
    drop(tokens);
    take_imports(&mut state, 0, &base);
    state.files[0].base = base;
    state.files[0].templates = taken
        .into_iter()
        .map(|t| (t.name.clone(), Rc::new(t)))
        .collect();
    STATE.with(|s| {
        *s.borrow_mut() = state;
        let mut s = s.borrow_mut();
        for _ in 0..ROUNDS {
            let before = s.copies.len();
            let mut scratch_errors = Vec::new();
            for f in 0..s.files.len() {
                let _ = s.file_tokens(f, 0, &mut scratch_errors);
            }
            if s.copies.len() == before {
                break;
            }
        }
    });
    timings.record("prepare", begin.elapsed());
    let mut last = None;
    for _ in 0..ROUNDS {
        let round_begin = Instant::now();
        let (tokens, found) = STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.grew = false;
            s.placed.clear();
            for file in &mut s.files {
                file.emitted = None;
            }
            let mut errors = Vec::new();
            let tokens = s.file_tokens(0, 0, &mut errors);
            (tokens, errors)
        });
        timings.record("prepare", round_begin.elapsed());
        if !found.is_empty() {
            last = Some(Err(found.into_iter().chain(pre.iter().cloned()).collect()));
            break;
        }
        let result = attempt(tokens, pre.clone(), timings);
        // A module that was read before another asked it for a copy is read
        // again, with the copy.
        let grew_begin = Instant::now();
        let grew = STATE.with(|s| {
            let s = s.borrow();
            s.grew
                || s.files.iter().enumerate().any(|(file, f)| {
                    f.emitted
                        .is_some_and(|had| s.copies.iter().filter(|c| c.0 == file).count() > had)
                })
        });
        timings.record("prepare", grew_begin.elapsed());
        last = Some(result);
        if !grew {
            break;
        }
    }
    let post_begin = Instant::now();
    let result = last.expect("one round ran");
    let result = STATE.with(|s| put_back(&s.borrow(), result));
    STATE.with(|s| *s.borrow_mut() = State::default());
    timings.record("prepare", post_begin.elapsed());
    result
}

/// Expands whole-number type parameters across a standalone module and its
/// imports before running `f` (used by `check_module` on unreached files).
pub(crate) fn run_module(
    name: &str,
    library: &Library,
    mut f: impl FnMut() -> Result<Vec<Error>, Vec<Error>>,
) -> Result<Vec<Error>, Vec<Error>> {
    let mut state = State::default();
    state.files.push(FileState::default());
    module_file(&mut state, library, name, false);
    if state.modules.is_empty() {
        STATE.with(|s| *s.borrow_mut() = State::default());
        return f();
    }
    STATE.with(|s| {
        *s.borrow_mut() = state;
        let mut s = s.borrow_mut();
        for _ in 0..ROUNDS {
            let before = s.copies.len();
            let mut scratch_errors = Vec::new();
            for file in 1..s.files.len() {
                let _ = s.file_tokens(file, 0, &mut scratch_errors);
            }
            if s.copies.len() == before {
                break;
            }
        }
    });
    let mut last = None;
    for _ in 0..ROUNDS {
        STATE.with(|s| {
            let mut s = s.borrow_mut();
            s.grew = false;
            s.placed.clear();
            for file in &mut s.files {
                file.emitted = None;
            }
        });
        let result = f();
        let grew = STATE.with(|s| {
            let s = s.borrow();
            s.grew
                || s.files.iter().enumerate().any(|(file, f)| {
                    f.emitted
                        .is_some_and(|had| s.copies.iter().filter(|c| c.0 == file).count() > had)
                })
        });
        last = Some(result);
        if !grew {
            break;
        }
    }
    let result = last.expect("one round ran");
    let result = STATE.with(|s| {
        let s = s.borrow();
        match result {
            Ok(warnings) => Ok(put_back_errors(&s, warnings, false)),
            Err(errors) => Err(put_back_errors(&s, errors, true)),
        }
    });
    STATE.with(|s| *s.borrow_mut() = State::default());
    result
}

fn put_back_errors(state: &State, errors: Vec<Error>, says: bool) -> Vec<Error> {
    errors
        .into_iter()
        .map(|mut e| {
            let mut note = String::new();
            // A place in a module is the module's lines, and a place in a
            // copy is in lines after those of the module.
            let within = e.pos.line % STEP;
            if within >= LINES {
                let id = within / LINES - 1;
                e.pos.line = e.pos.line - within + within % LINES;
                if let Some((file, name, args)) = state.copies.get(id)
                    && let Some(template) = state.files[*file].templates.get(name)
                    && says
                {
                    let given: Vec<String> = (template.params.iter().zip(args))
                        .map(|(p, a)| match a {
                            CopyArg::Const(n) => format!("`{}` as {n}", p.name),
                            CopyArg::Dyn => format!("`{}` as a runtime size", p.name),
                        })
                        .collect();
                    note = format!(", with {}", given.join(" and "));
                }
            }
            e.message = format!("{}{note}", written(&e.message));
            e.fix = e.fix.map(|f| written(&f));
            e.goal = e.goal.map(|g| written(&g));
            e
        })
        .collect()
}

/// Puts each error and warning found in a copy at the place the item has,
/// says the numbers it was found for, and writes the name of each copy as it
/// is written in a file.
fn put_back(state: &State, result: Result<Checked, Vec<Error>>) -> Result<Checked, Vec<Error>> {
    // An error says the numbers its copy was made for. A warning does not, as
    // it is about the item, which a copy no code reaches is dead in as much as
    // the item is.
    let fix =
        |errors: Vec<Error>, says: bool| -> Vec<Error> { put_back_errors(state, errors, says) };
    match result {
        Ok(mut checked) => {
            checked.warnings = fix(checked.warnings, false);
            // An item that no use asks a copy of is dead, as one that `main`
            // does not reach is.
            for template in state.files[0].templates.values() {
                if !template.broken
                    && !state
                        .copies
                        .iter()
                        .any(|(file, name, _)| *file == 0 && *name == template.name)
                {
                    checked.warnings.push(
                        Error::new(
                            template.pos,
                            format!(
                                "the {} `{}` is dead code: `main` does not reach it",
                                if template.is_struct {
                                    "struct"
                                } else {
                                    "function"
                                },
                                template.name
                            ),
                        )
                        .with_fix("delete it, or use it from code that `main` reaches"),
                    );
                }
            }
            Ok(checked)
        }
        Err(errors) => Err(fix(errors, true)),
    }
}

/// The text with the name of each copy as a file writes it: `top#4` as
/// `top[4]`, and `blend#dyn,dyn` as `blend`.
fn written(text: &str) -> String {
    let chars: Vec<char> = text.chars().collect();
    let mut out = String::with_capacity(text.len());
    let mut i = 0;
    while i < chars.len() {
        if chars[i] == '#'
            && i > 0
            && (chars[i - 1].is_alphanumeric() || chars[i - 1] == '_')
            && let Some((parts, has_dyn, end)) = parse_copy_suffix(&chars, i + 1)
        {
            if !has_dyn {
                out.push('[');
                out.push_str(&parts.join(", "));
                out.push(']');
            }
            i = end;
        } else {
            out.push(chars[i]);
            i += 1;
        }
    }
    out
}

/// Parses a `#...` copy suffix starting at `start` (after `#`), where each
/// comma-separated part is either ASCII digits or `"dyn"`.
fn parse_copy_suffix(chars: &[char], start: usize) -> Option<(Vec<String>, bool, usize)> {
    let mut j = start;
    let mut parts = Vec::new();
    let mut has_dyn = false;
    loop {
        if j < chars.len() && chars[j].is_ascii_digit() {
            let mut num = String::new();
            while j < chars.len() && chars[j].is_ascii_digit() {
                num.push(chars[j]);
                j += 1;
            }
            parts.push(num);
        } else if chars.get(j..j + 3) == Some(&['d', 'y', 'n'])
            && !chars
                .get(j + 3)
                .is_some_and(|c| c.is_alphanumeric() || *c == '_')
        {
            has_dyn = true;
            parts.push("dyn".to_string());
            j += 3;
        } else {
            return None;
        }
        if chars.get(j) == Some(&',') {
            j += 1;
        } else {
            break;
        }
    }
    if chars
        .get(j)
        .is_some_and(|c| c.is_alphanumeric() || *c == '_')
    {
        return None;
    }
    Some((parts, has_dyn, j))
}
