//! Builds the syntax tree of a file from its tokens, following the grammar
//! in `knowledge/grammar.md`. It accepts the part of the grammar the
//! compiler builds so far, and reports anything else the grammar allows as
//! not supported yet.

use std::collections::{HashMap, HashSet};
use std::sync::Arc;

use crate::diag::{Error, Pos};
use crate::lexer::{Piece, Tok, Token};

mod effects_with_and_try;
mod for_arrays;
pub use for_arrays::For;
mod functions_calls_and_lambdas;
mod mut_parameters;
pub(crate) use mut_parameters::{changed_place, gives_back, own_result};
mod lift;
pub(crate) use lift::{call_env_name, env_name};
mod lists_and_text;
mod loops;
pub use loops::{Loop, Over, Range};
mod match_and_patterns;
mod numbers_and_operators;
pub mod outline;
mod structs_tuples_and_enums;
pub use structs_tuples_and_enums::{CaseDef, Enum, Field, Struct};
mod top_values;
pub(crate) use top_values::{function_name as top_value_fn_name, value_name};
mod traits;
mod units;
pub(crate) use units::gcd_u128;
pub use units::{UnitDef, UnitExpr};

use effects_with_and_try::{Block, Line, split};
pub use effects_with_and_try::{EffectDef, is_operation};
pub use lists_and_text::Part;
use match_and_patterns::{hidden, starts_pattern, taken_apart};
pub use numbers_and_operators::ArithOp;
use numbers_and_operators::{compared, number};
pub use traits::{Derive, Impl, Trait, Without};

/// The definitions of a file, each kind in the order they are written.
#[derive(Debug, Default, PartialEq, Eq)]
pub struct File {
    /// The module each number of a place says, by that number, as the map of an
    /// executable names them: the module of the standard library, the file of a
    /// project's module with its path as a module's name, and the file that is
    /// built, which is number 0. Empty until the checker reads the modules.
    pub modules: Vec<(usize, String)>,
    // Each item is shared, so that the prelude's, which is parsed once in a
    // process, is not copied into each file that is checked.
    pub functions: Vec<Arc<Function>>,
    pub structs: Vec<Arc<Struct>>,
    pub enums: Vec<Arc<Enum>>,
    pub traits: Vec<Arc<Trait>>,
    pub effects: Vec<EffectDef>,
    pub units: Vec<Arc<UnitDef>>,
    pub impls: Vec<Arc<Impl>>,
    pub withouts: Vec<Without>,
    pub derives: Vec<Derive>,
    /// The `use` lines, which come before every other item.
    pub uses: Vec<Use>,
    /// The names of the items written with `pub`, in a file of the library.
    pub exports: Vec<String>,
    /// Every name written after the `use` lines, when there are any.
    pub written: HashSet<String>,
    /// Each name the file writes where it may mean a name of another module:
    /// not after a `.`, not where an item is named, and not before a `:`.
    /// Where the file binds the name itself is for the checker to find.
    pub idents: Vec<(String, Pos)>,
    /// Whether the file writes a float: a literal with a point or an exponent,
    /// or the name `f32` or `f64`.
    pub floats: bool,
    /// Every name written with the name of an imported module before it, as
    /// in `transaction.begin(db)`.
    pub qualified: Vec<Qualified>,
    /// What the file uses that is not built yet, which the parser read past
    /// by putting an `Expr::Unbuilt` or an unbuilt `Type` in its place, so
    /// that the rest of the file is checked.
    pub unbuilt: Vec<Error>,
    /// For each function that has a `Function` made for it, by the place of
    /// its name, the name of the struct that holds its arguments, which is made
    /// with it, and the comment on the function.
    pub args: Vec<(Pos, String, String)>,
    /// For a file that writes `Describe`, the comment on each struct, field,
    /// enum, and case that has one, by its name, as `Note` or `Note.title`.
    pub abouts: Vec<(String, String)>,
    /// The source of the file that is built, for the comments that are read from
    /// it when a module asks for them. `None` for a module.
    pub text: Option<Arc<str>>,
}

/// A name written with the name of an imported module before it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Qualified {
    /// The module, as its `use` names it.
    pub module: String,
    /// The name the module is written as, and where it is.
    pub written: (String, Pos),
    /// The name of the module's, and where it is.
    pub name: (String, Pos),
}

/// A `use` line: the module's name, one part at a time, and the names listed
/// from it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Use {
    /// Where `use` is.
    pub pos: Pos,
    pub module: Vec<(String, Pos)>,
    /// The name the module is imported as, when `as` gives one.
    pub alias: Option<(String, Pos)>,
    /// Whether the module's names are listed. A `use` with no list brings in
    /// the module itself; a `use` with both `as` and a list brings in both.
    pub listed: bool,
    pub names: Vec<Listed>,
}

/// A name a `use` lists, and the name `as` gives it in the file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Listed {
    pub name: String,
    pub pos: Pos,
    pub alias: Option<(String, Pos)>,
}

impl Use {
    /// The name that stands for the module in the file that imports it: its
    /// last segment, or the name `as` gives.
    pub fn called(&self) -> (&str, Pos) {
        match &self.alias {
            Some((name, pos)) => (name, *pos),
            None => {
                let (name, pos) = self.module.last().expect("a module has a name");
                (name, *pos)
            }
        }
    }
}

/// A type parameter, as in `[T: Named]` or `[A, out B]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Generic {
    pub name: String,
    pub pos: Pos,
    /// Where `out` is written, if it is.
    pub out: Option<Pos>,
    /// The trait after `:`, if there is one.
    pub bound: Option<Type>,
    /// The type after `=`, which a use that leaves the parameter out gets.
    pub default: Option<Type>,
}

impl Function {
    /// The comment above the `requires` whose expression is `requirement`.
    pub fn note(&self, requirement: &Expr) -> Option<&str> {
        let at = requirement.pos();
        (self.notes.iter())
            .find(|(pos, _)| *pos == at)
            .map(|(_, note)| note.as_str())
    }
}

/// A function definition.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Function {
    pub name: String,
    pub pos: Pos,
    pub generics: Vec<Generic>,
    pub params: Vec<Param>,
    /// The type after `->`, if there is one.
    pub result: Option<Type>,
    /// The name the signature gives the result, if it gives one.
    pub result_name: Option<(String, Pos)>,
    pub effects: Effects,
    /// What the caller owes, one expression for each `requires`.
    pub requires: Vec<Expr>,
    /// The `requires` that name a trait, as `requires Pair[A, B]`, which the
    /// parser leaves among `requires` and the checker moves here.
    pub needs: Vec<Expr>,
    /// The comment above a `requires`, by where its expression is: the message
    /// a caller that fails it is told.
    pub notes: Vec<(Pos, String)>,
    /// What the function gives, one expression for each `ensures`.
    pub ensures: Vec<Expr>,
    /// The measure that proves the function ends, one expression for each of
    /// its parts, as `decreases a, b` writes them. It is empty when the function
    /// has none.
    pub decreases: Vec<Expr>,
    pub body: Vec<Stmt>,
    /// Where the `}` that closes the body is.
    pub end: Pos,
}

/// The effects in angle brackets, each with where it is written.
type Effects = Vec<(String, Pos)>;

/// Whether each parameter of a function type is marked `take`, and whether
/// each is marked `mut`.
pub(crate) type Marks = (Vec<bool>, Vec<bool>);

/// A function's name and where it is, its type parameters, its
/// parameters, its result with the name it is given, and its effects.
type Signature = (
    String,
    Pos,
    Vec<Generic>,
    Vec<Param>,
    Option<Type>,
    Option<(String, Pos)>,
    Effects,
);

/// A function's signature and its contracts: what its `requires` lines say,
/// then what its `ensures` lines say.
/// A place where a name is not a bound of a range, other than inside another type.
#[derive(Clone, Copy, Debug)]
enum NoNames {
    Field,
    Var,
}

type BodySignature = (
    String,
    Pos,
    Vec<Generic>,
    Vec<Param>,
    Option<Type>,
    Option<(String, Pos)>,
    Effects,
    Vec<Expr>,
    Vec<Expr>,
    Vec<Expr>,
    Vec<(Pos, String)>,
);

/// A parameter, its type, and its default, if it has one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Param {
    pub name: String,
    pub pos: Pos,
    pub ty: Type,
    pub default: Option<Expr>,
    /// Whether the parameter is marked `take`, which a parameter marked
    /// `mut` is once it is lowered.
    pub take: bool,
    /// Whether the parameter is marked `mut`: the function changes it for
    /// its caller, and is lowered to take it and give it back.
    pub mutable: bool,
    /// For a parameter of a function type, whether each of the function's
    /// own parameters is marked `take`, which one marked `mut` is once the
    /// type is lowered.
    pub takes: Vec<bool>,
    /// For a parameter of a function type, whether each of the function's
    /// own parameters is marked `mut`.
    pub muts: Vec<bool>,
    /// For a parameter of a function type, the effects the function carries.
    pub effects: Effects,
    /// Whether it is written after the `;` of the parameter list, so that a
    /// call gives it by name and never by position.
    pub by_name: bool,
}

/// A type: a name, and the types in brackets after it, if any. A tuple
/// type has no name, and its elements are its `args`. A function type has
/// no name either, and its `args` are the types of its parameters followed
/// by the type it gives.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Type {
    /// The name, which is `UNBUILT` for a type that is not built yet.
    pub name: String,
    pub pos: Pos,
    pub args: Vec<Type>,
    /// Whether it is a function type, written `fn(T) -> U`.
    pub function: bool,
    /// The bounds of a range type, written `a..b`, whose name is `RANGE`: the
    /// first, and the end, which the range stops short of.
    pub range: Option<(Bound, Bound)>,
    /// The statement a proof's type is, written as a boolean expression, whose
    /// name is `STATEMENT`.
    pub statement: Option<Box<Expr>>,
    /// The sizes of an array type, written `[3]f32` or `[n]f32`, or of a
    /// matrix, written `[2, 3]f32` or `[h, w, 3]f32`, whose name is `ARRAY`
    /// and whose one `args` is the type of its elements. It is empty for any
    /// other type.
    pub sizes: Vec<ArraySize>,
    /// The optional parameter names of a function type, written
    /// `fn(i: Nat, p: i < n) -> ...`, in parameter order. Empty when none
    /// of the parameters is named or when this is not a function type.
    pub param_names: Vec<Option<String>>,
    /// The optional unit-of-measure annotation attached to a numeric or range
    /// type, written `f32<m>`, `f64<m / s>`, or `0..60<s>`.
    pub unit: Option<Box<UnitExpr>>,
}

/// A dimension of an array or matrix type: a compile-time constant or an
/// immutable runtime `Nat`/`Pos` binding name.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum ArraySize {
    Const(u64),
    Var(String),
}

impl ArraySize {
    pub fn written(&self) -> String {
        match self {
            ArraySize::Const(n) => n.to_string(),
            ArraySize::Var(name) => name.clone(),
        }
    }
}

/// A bound of a range type: a whole number written out, the name of a
/// parameter of the function the type is written in, or the `size` of one.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Bound {
    Number(i128),
    Name(String),
    /// `xs.size`, the size of a name.
    Size(String),
}

impl Bound {
    fn written(&self) -> String {
        match self {
            Bound::Number(n) => n.to_string(),
            Bound::Name(n) => n.clone(),
            Bound::Size(n) => format!("{n}.size"),
        }
    }

    /// The expression a bound is in a clause, with `pos` for its places.
    fn expr(&self, pos: Pos) -> Option<Expr> {
        let name = |n: &str| Expr::Name {
            name: n.to_string(),
            pos,
        };
        match self {
            Bound::Number(_) => None,
            Bound::Name(n) => Some(name(n)),
            Bound::Size(n) => Some(Expr::Field {
                of: Box::new(name(n)),
                name: "size".to_string(),
                pos,
            }),
        }
    }

    /// The name that the bound is about, if it is about one.
    pub fn named(&self) -> Option<&str> {
        match self {
            Bound::Number(_) => None,
            Bound::Name(n) | Bound::Size(n) => Some(n),
        }
    }
}

/// The name of a type that is not built yet, as an array type is. It is no
/// name a program can write. Its `args` are the names written inside it and
/// the type of its elements, so that what names a type parameter still does.
pub const UNBUILT: &str = "?";

/// The name of a range type, written `a..b`. It is no name a program can
/// write, and the bounds are in the type's `range`.
pub const RANGE: &str = "..";

/// The name of an array type, written `[3]f32`. It is no name a program can
/// write, and the number of elements is in the type's `length`.
pub const ARRAY: &str = "[]";

/// The name of a type that is a statement: a boolean expression, such as
/// `a < 10`, that a proof is a value of.
pub const STATEMENT: &str = "<statement>";

impl Type {
    /// How the type is written in the source.
    pub fn written(&self) -> String {
        let args: Vec<String> = self.args.iter().map(Type::written).collect();
        let base = if let Some((first, end)) = &self.range {
            format!("{}..{}", first.written(), end.written())
        } else if !self.sizes.is_empty() {
            let sizes: Vec<String> = self.sizes.iter().map(ArraySize::written).collect();
            format!("[{}]{}", sizes.join(", "), args.join(", "))
        } else if self.function {
            let (gives, params) = args.split_last().expect("a result");
            let params: Vec<String> = params
                .iter()
                .enumerate()
                .map(
                    |(i, p)| match self.param_names.get(i).and_then(|n| n.as_deref()) {
                        Some(name) => format!("{name}: {p}"),
                        None => p.clone(),
                    },
                )
                .collect();
            if self
                .args
                .last()
                .is_some_and(|g| g.name.is_empty() && !g.function && g.args.is_empty())
            {
                format!("fn({})", params.join(", "))
            } else {
                format!("fn({}) -> {gives}", params.join(", "))
            }
        } else if self.name.is_empty() {
            format!("({})", args.join(", "))
        } else if args.is_empty() {
            self.name
                .split('@')
                .next()
                .unwrap_or(&self.name)
                .to_string()
        } else {
            format!(
                "{}[{}]",
                self.name.split('@').next().unwrap_or(&self.name),
                args.join(", ")
            )
        };
        match &self.unit {
            Some(u) => format!("{base}<{}>", u.written()),
            None => base,
        }
    }

    /// Whether the type is one that is not built yet.
    pub fn unbuilt(&self) -> bool {
        self.name == UNBUILT
    }

    /// Whether the type is syntactically a proof: a boolean statement, a
    /// tuple of syntactic proofs, or a function type whose result is one.
    pub fn is_syntactic_proof(&self) -> bool {
        self.statement.is_some()
            || (self.name.is_empty()
                && !self.function
                && !self.args.is_empty()
                && self.args.iter().all(Type::is_syntactic_proof))
            || self.is_proof_fn()
    }

    /// Whether the type is a function type whose result is syntactically a
    /// proof, such as `fn(i: Nat, p: i < n) -> xs[i] <= xs[j]`.
    pub fn is_proof_fn(&self) -> bool {
        self.function && self.args.last().is_some_and(Type::is_syntactic_proof)
    }
}

/// A statement of a block.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Stmt {
    /// `x = e` or `x: T = e`, which defines a name, or `mut x = e` or
    /// `mut x: T = e`, which defines a name that can change. Whether a
    /// bare `x = e` defines `x` or assigns to a `mut` is for the checker to
    /// decide.
    Define {
        name: String,
        pos: Pos,
        ty: Option<Type>,
        var: bool,
        value: Expr,
    },
    /// `x.f = e`, which assigns to a field of `x`, or to a field of a field
    /// for each further name.
    Assign {
        name: String,
        pos: Pos,
        fields: Vec<Named>,
        /// `x[i] = e` and `x.f[i] = e`, which assign to one element of an array:
        /// the array, written as it is read, and the index.
        at: Element,
        value: Expr,
    },
    /// `(a, mut b) = e`, which takes a tuple apart. Whether each bare name
    /// in it defines a name or assigns to a `mut` is for the checker to
    /// decide.
    Destructure {
        pattern: Pattern,
        ty: Option<Type>,
        value: Expr,
    },
    Expr(Expr),
}

/// An expression.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Expr {
    /// What is not built yet, whose place the parser kept so that the rest
    /// of the file is checked. It has no type, and nothing is said of it.
    Unbuilt {
        pos: Pos,
    },
    /// `hole(name)`, which stands in for code or a proof not yet written.
    Hole {
        name: String,
        pos: Pos,
    },
    /// A string literal with its escapes applied.
    Text {
        text: Vec<u8>,
        pos: Pos,
    },
    /// A whole number literal, with a `-` before it when it is written
    /// with one. It keeps its source spelling, and its value is kept as the
    /// size of the number, which is the largest value that fits when the
    /// number is larger than any type holds.
    Number {
        text: String,
        magnitude: u128,
        negative: bool,
        pos: Pos,
    },
    /// A float, as it is written, with a `-` before it if `negative`.
    Float {
        text: String,
        negative: bool,
        pos: Pos,
    },
    /// A string literal that holds expressions, as its parts in order.
    Interp {
        pos: Pos,
        parts: Vec<Part>,
    },
    Name {
        name: String,
        pos: Pos,
    },
    /// A call of a named function or of a name that holds a function, or
    /// the construction of a struct.
    Call(Call),
    /// `e.name`, which reads a field, or names a case in full when `e` is
    /// the name of an enum.
    Field {
        of: Box<Expr>,
        name: String,
        /// Where the field's name is.
        pos: Pos,
    },
    /// A case written with a leading dot, as in `.none` or `.cat(c)`, with
    /// the value it holds, if one is written.
    Case {
        name: String,
        /// Where the dot is.
        pos: Pos,
        payload: Option<Box<Expr>>,
    },
    Match(Box<Match>),
    /// `left + right`, `left - right`, or `left * right`.
    Arith {
        op: ArithOp,
        left: Box<Expr>,
        right: Box<Expr>,
        /// Where the operator is.
        op_pos: Pos,
    },
    /// A tuple, `()` or one of two values or more.
    Tuple {
        /// Where the `(` is.
        pos: Pos,
        items: Vec<Expr>,
    },
    Lambda(Box<Lambda>),
    /// A list written out, `[]` or `[a, b, c]`.
    List {
        /// Where the `[` is.
        pos: Pos,
        items: Vec<Expr>,
    },
    /// `of[index]`.
    Index {
        of: Box<Expr>,
        index: Box<Expr>,
        /// Where the `[` is.
        pos: Pos,
    },
    /// `of[a..b]`, `of[..b]`, or `of[a..]`, the part of `of` from `a` up to
    /// `b`, where a left-out end is the start or the size.
    Slice {
        of: Box<Expr>,
        from: Option<Box<Expr>>,
        to: Option<Box<Expr>>,
        /// Where the `[` is.
        pos: Pos,
    },
    /// `loop i in a..b { ... }`, or an open-ended `loop { ... }`.
    Loop(Box<Loop>),
    /// `for i { e }`, the array whose element at each index is `e`, or
    /// `for i, j { e }`, the matrix.
    For(Box<For>),
    /// `break`, which ends the nearest `loop` around it.
    Break {
        pos: Pos,
    },
    /// `return e`, or `return` alone, which leaves the nearest function or
    /// lambda with `e` as its value.
    Return {
        value: Option<Box<Expr>>,
        pos: Pos,
    },
}

/// A lambda: a block, with `fn` and the names of its parameters before it
/// when it takes any.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Lambda {
    /// Where it starts: at `fn`, or at the `{` when it takes no parameters.
    pub pos: Pos,
    /// The type parameters written in brackets after `fn`.
    pub generics: Vec<Generic>,
    pub params: Vec<Named>,
    /// The type written for each parameter, if it is, and the one written for
    /// the result.
    pub types: Vec<Option<Type>>,
    /// Whether each parameter is marked `mut` before its type, which the
    /// lambda changes for its caller, as a function does.
    pub mutable: Vec<bool>,
    /// Whether each parameter is marked `take` before its type.
    pub takes: Vec<bool>,
    pub result: Option<Type>,
    pub body: Vec<Stmt>,
    /// Where the `}` that closes its body is.
    pub end: Pos,
}

/// `match e { pattern { ... } ... }`, or what is read as one: `if`,
/// `not`, `and`, and `or`, each a `match` on a `bool` with a block for
/// `.true` and one for `.false`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Match {
    /// Where it starts: at `match`, `if`, or `not`, or at the left side of
    /// `and` and `or`.
    pub pos: Pos,
    pub of: Expr,
    pub arms: Vec<Arm>,
    pub form: Form,
    /// The name of the proof, where it was written `match check(c) { .some(p)
    /// { a } .none { b } }`, which is read as `if c { a } else { b }` and is
    /// held to what `check` may test.
    pub checked: Option<(String, Pos)>,
}

/// How a `match` is written.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Form {
    Match,
    /// `if c { a } else { b }`, whose blocks are those of `.true` and then
    /// `.false`. Without `else`, the block of `.false` is empty.
    If {
        otherwise: bool,
    },
    /// `not c`, whose blocks give `false` for `.true` and `true` for
    /// `.false`.
    Not,
    /// `a and b`, whose blocks give `b` for `.true` and `false` for
    /// `.false`.
    And,
    /// `a or b`, whose blocks give `true` for `.true` and `b` for `.false`.
    Or,
    /// `try e`, which matches what `Try.split(e)` gives: the block of `.go`
    /// gives the value it holds, and that of `.stop` returns the one it
    /// holds.
    Try,
    /// `a ?? b`, which matches what `Try.split(a)` gives: the block of `.go`
    /// gives the value it holds, and that of `.stop` evaluates `b`.
    Fallback,
    /// `e is p`, which tests whether `e` matches `p` (without bindings) and
    /// gives `true` when it does and `false` otherwise.
    Is,
}

/// A pattern of a `match` and the block that runs when it matches.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arm {
    pub pattern: Pattern,
    pub body: Vec<Stmt>,
    /// Where the `}` that closes the block is.
    pub end: Pos,
}

/// A pattern: a bare name, which matches anything and names it, a case
/// with a leading dot and the pattern for what it holds, if it holds one,
/// or a tuple of patterns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Pattern {
    Bind {
        name: String,
        /// Where the name is.
        pos: Pos,
        /// Where `mut` is, if the name is marked as one that can change.
        var: Option<Pos>,
    },
    Case {
        /// The enum written before the dot, as in `b.T.case` or `T.case`,
        /// with where it starts, if any.
        qualifier: Option<Box<(String, Pos)>>,
        name: String,
        /// Where the dot before the case name is.
        pos: Pos,
        inner: Option<Box<Pattern>>,
    },
    Tuple {
        /// Where the `(` is.
        pos: Pos,
        items: Vec<Pattern>,
    },
    /// A list of exactly as many elements as there are patterns, each of
    /// which matches its element.
    List {
        /// Where the `[` is.
        pos: Pos,
        items: Vec<Pattern>,
    },
    /// A whole number or a character, which matches a value equal to it.
    Number {
        text: String,
        magnitude: u128,
        negative: bool,
        pos: Pos,
    },
    /// A text, which matches a text equal to it.
    Text { text: Vec<u8>, pos: Pos },
    /// A `code { ... }` pattern that matches a `Code[T]` value against a
    /// typed Smith expression shape, with `run(name)` binding sub-terms as
    /// `Code[...]` values.
    Code { pos: Pos, body: Vec<Stmt> },
}

impl Pattern {
    /// Where the pattern starts.
    pub fn pos(&self) -> Pos {
        match self {
            Pattern::Bind { pos, var, .. } => var.unwrap_or(*pos),
            Pattern::Case { qualifier, pos, .. } => {
                qualifier.as_deref().map_or(*pos, |(_, at)| *at)
            }
            Pattern::Tuple { pos, .. }
            | Pattern::List { pos, .. }
            | Pattern::Number { pos, .. }
            | Pattern::Text { pos, .. }
            | Pattern::Code { pos, .. } => *pos,
        }
    }
}

impl Expr {
    /// Where the expression starts.
    pub fn pos(&self) -> Pos {
        match self {
            Expr::Text { pos, .. }
            | Expr::Number { pos, .. }
            | Expr::Float { pos, .. }
            | Expr::Interp { pos, .. }
            | Expr::Name { pos, .. }
            | Expr::Case { pos, .. }
            | Expr::Tuple { pos, .. }
            | Expr::List { pos, .. }
            | Expr::Unbuilt { pos }
            | Expr::Hole { pos, .. }
            | Expr::Break { pos }
            | Expr::Return { pos, .. } => *pos,
            Expr::Index { of, .. } | Expr::Slice { of, .. } => of.pos(),
            Expr::Loop(l) => l.pos,
            Expr::For(f) => f.pos,
            Expr::Call(call) => call.pos,
            Expr::Field { of, .. } => of.pos(),
            Expr::Arith { left, .. } => left.pos(),
            Expr::Match(m) => m.pos,
            Expr::Lambda(l) => l.pos,
        }
    }
}

/// A call of a named function, or the construction of a struct, which is
/// written as a call. A function of a trait may be named with its trait,
/// as in `Named.name_of(x)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Call {
    /// The call whose result this calls, as `chosen()` in `chosen()(x)`, which
    /// gives a function with a name. Its `callee` is then empty.
    pub through: Option<Box<Expr>>,
    /// The name before the `.`, and where it is, if one is written.
    pub qualifier: Option<(String, Pos)>,
    /// The types in brackets after the qualifier, as in `Describe[Note].describe(d)`,
    /// which name the types a trait's function is for. They are written as
    /// expressions, and the checker reads them as the types they name.
    pub type_args: Vec<Expr>,
    pub callee: String,
    /// Where the call starts, which is where its qualifier is if it has
    /// one.
    pub pos: Pos,
    /// Where the callee's own name is.
    pub name_pos: Pos,
    pub args: Vec<Arg>,
    /// Where the closing parenthesis is, or where the lambda after the call
    /// starts when it has no parentheses.
    pub end: Pos,
}

impl Call {
    /// The `..[take] expr` base of a struct update, if this call starts with one.
    pub fn base(&self) -> Option<&Arg> {
        self.args.first().filter(|a| a.spread.is_some())
    }

    /// The regular arguments of a call, excluding any leading struct-update base.
    pub fn field_args(&self) -> &[Arg] {
        if self.base().is_some() {
            &self.args[1..]
        } else {
            &self.args
        }
    }
}

/// An argument, given by position or by the name of its parameter, or a
/// lambda written after the call, which is its last argument and is for its
/// last parameter.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Arg {
    pub name: Option<(String, Pos)>,
    pub value: Expr,
    /// Whether it is a lambda written after the call.
    pub after: bool,
    /// Where `mut` is written before it, if it is: the call changes it.
    pub mutable: Option<Pos>,
    /// Whether the call it is passed `mut` to was lowered to assign the
    /// value the call gives back to it.
    pub given_back: bool,
    /// Whether that call was lowered to also keep what its function gives,
    /// as `t = f(mut c)` does.
    pub keeps: bool,
    /// Where `take` is written before it, if it is: the call gives it away.
    pub take: Option<Pos>,
    /// Whether the source writes it inside the parentheses of the call, where
    /// `take` can be written before it, and not a lambda after the call,
    /// or an argument the parser makes.
    pub written: bool,
    /// Where `|>` piped this argument into the call, if it was piped:
    /// a piped argument cannot be `mut` or `take`.
    pub piped: Option<Pos>,
    /// Where `..` is written before this argument, if it is the base of a
    /// struct update (`S(..base, field: value)` or `S(..take base, ...)`).
    pub spread: Option<Pos>,
}

/// Parses a file into its definitions.
///
/// Every definition and every statement is parsed on its own, so a mistake
/// in one is reported and does not hide a mistake in another. Within one
/// statement, or one function's signature, only the first mistake is
/// reported, as what follows it cannot be read with any confidence.
pub fn parse(tokens: &[Token]) -> Result<File, Vec<Error>> {
    parse_file(tokens, false, &[], &|prefix, _| prefix == "std")
}

/// Parses a file with a predicate that tells whether `use prefix (names...)`
/// imports submodules `prefix.<name>` rather than names from module `prefix`.
pub fn parse_with_groups(
    tokens: &[Token],
    is_group: &dyn Fn(&str, &[&str]) -> bool,
) -> Result<File, Vec<Error>> {
    parse_file(tokens, false, &[], is_group)
}

/// Parses a file of the library, in which an item may be written with `pub`
/// and the names of those items are the file's exports.
pub fn parse_library(tokens: &[Token]) -> Result<File, Vec<Error>> {
    parse_file(tokens, true, &[], &|prefix, _| prefix == "std")
}

/// Parses a file of the library with a predicate that tells whether
/// `use prefix (names...)` imports submodules rather than listed names.
pub fn parse_library_with_groups(
    tokens: &[Token],
    is_group: &dyn Fn(&str, &[&str]) -> bool,
) -> Result<File, Vec<Error>> {
    parse_file(tokens, true, &[], is_group)
}

/// Parses a piece of a library module with the module aliases from its `use`
/// lines already known.
pub fn parse_library_with(
    tokens: &[Token],
    modules: &[(String, String)],
) -> Result<File, Vec<Error>> {
    parse_file(tokens, true, modules, &|prefix, _| prefix == "std")
}

fn parse_file(
    tokens: &[Token],
    library: bool,
    initial_modules: &[(String, String)],
    is_group: &dyn Fn(&str, &[&str]) -> bool,
) -> Result<File, Vec<Error>> {
    let mut p = Parser {
        tokens,
        at: 0,
        errors: Vec::new(),
        unbuilt: Vec::new(),
        bound_names_allowed: false,
        no_names: None,
        name_bound_ok: false,
        in_return_type: false,
        trailing_lambda: TrailingLambda::Allow,
        in_index: false,
        binds: Vec::new(),
        modules: initial_modules.to_vec(),
        qualified: Vec::new(),
    };
    let mut uses = Vec::new();
    let mut exports = Vec::new();
    let mut items = false;
    let mut after_uses = 0;
    let mut functions = Vec::new();
    let mut structs = Vec::new();
    let mut enums = Vec::new();
    let mut traits = Vec::new();
    let mut effects = Vec::new();
    let mut units = Vec::new();
    let mut impls = Vec::new();
    let mut withouts = Vec::new();
    let mut derives = Vec::new();
    loop {
        p.skip_newlines();
        let start = p.at;
        let mut public = false;
        // The file that is built may write `pub` before any item, so a file
        // with `main` can also export items for tests or other modules.
        let pub_type =
            matches!(p.peek(1), Tok::Ident(w) if w == "type") && matches!(p.peek(2), Tok::Ident(_));
        let pub_unit =
            matches!(p.peek(1), Tok::Ident(w) if w == "unit") && matches!(p.peek(2), Tok::Ident(_));
        let pub_value =
            matches!(p.peek(1), Tok::Ident(_)) && matches!(p.peek(2), Tok::Punct(":" | "="));
        if p.tok() == &Tok::Keyword("pub")
            && (library
                || matches!(
                    p.peek(1),
                    Tok::Keyword("fn" | "struct" | "enum" | "trait" | "effect" | "effects")
                )
                || pub_type
                || pub_unit
                || pub_value)
        {
            public = true;
            p.bump();
        }
        let before = (functions.len(), structs.len(), enums.len(), traits.len());
        let effects_before = effects.len();
        let units_before = units.len();
        let is_use = p.tok() == &Tok::Keyword("use");
        let late = items && is_use;
        if !matches!(p.tok(), Tok::Eof | Tok::Keyword("use")) {
            items = true;
        }
        match p.tok() {
            Tok::Eof => break,
            Tok::Keyword("use") => match p.use_line() {
                Ok(u) if late => {
                    p.errors.push(
                        Error::new(u.pos, "`use` comes before every other item of the file")
                            .with_fix("move this line to the top of the file"),
                    );
                }
                Ok(u) => {
                    if !u.listed {
                        let (name, _) = u.called();
                        let module: Vec<&str> = u.module.iter().map(|(n, _)| n.as_str()).collect();
                        p.modules.push((name.to_string(), module.join(".")));
                    } else if let Some((alias, _)) = &u.alias {
                        let module: Vec<&str> = u.module.iter().map(|(n, _)| n.as_str()).collect();
                        p.modules.push((alias.clone(), module.join(".")));
                    } else {
                        let prefix: Vec<&str> = u.module.iter().map(|(n, _)| n.as_str()).collect();
                        let prefix = prefix.join(".");
                        let names: Vec<&str> = u.names.iter().map(|n| n.name.as_str()).collect();
                        if is_group(&prefix, &names) && !p.modules.iter().any(|(n, _)| n == &prefix)
                        {
                            for item in &u.names {
                                let called = item
                                    .alias
                                    .as_ref()
                                    .map_or(item.name.as_str(), |(a, _)| a.as_str());
                                p.modules
                                    .push((called.to_string(), format!("{prefix}.{}", item.name)));
                            }
                        }
                    }
                    uses.push(u);
                    after_uses = p.at;
                }
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("fn") => {
                if let Ok(f) = p.function(start, false) {
                    functions.extend(f);
                }
            }
            Tok::Keyword("struct") => match p.structure() {
                Ok(s) => structs.push(s),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Ident(word) if word == "type" && matches!(p.peek(1), Tok::Ident(_)) => {
                match p.alias() {
                    Ok(s) => structs.push(s),
                    Err(e) => {
                        p.errors.push(e);
                        p.skip_item(start);
                    }
                }
            }
            Tok::Ident(word) if word == "unit" && matches!(p.peek(1), Tok::Ident(_)) => {
                match p.unit_def() {
                    Ok(u) => units.push(u),
                    Err(e) => {
                        p.errors.push(e);
                        p.skip_item(start);
                    }
                }
            }
            Tok::Keyword("enum") => match p.enumeration() {
                Ok(e) => enums.push(e),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("trait") => match p.declare_trait() {
                Ok(t) => traits.push(t),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("effect") => match p.declare_effect() {
                Ok((e, operations)) => {
                    effects.push(e);
                    functions.extend(operations);
                }
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("effects") => match p.declare_group() {
                Ok(g) => effects.push(g),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("impl") => match p.implementation() {
                Ok(i) => impls.extend(i),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("without") => match p.without() {
                Ok(w) => withouts.push(w),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Keyword("derive") => match p.derive() {
                Ok(d) => derives.push(d),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            Tok::Ident(_) if matches!(p.peek(1), Tok::Punct(":" | "=")) => match p.top_value() {
                Ok(f) => functions.push(f),
                Err(e) => {
                    p.errors.push(e);
                    p.skip_item(start);
                }
            },
            _ => {
                let error = p.item();
                p.errors.push(error);
                p.skip_item(start);
            }
        }
        if public {
            // An operation of an effect is exported when it is written `pub`,
            // and not otherwise, whatever the effect is.
            if effects.len() == effects_before {
                exports.extend(
                    functions[before.0..]
                        .iter()
                        .map(|f| value_name(&f.name).unwrap_or(&f.name).to_string()),
                );
            } else {
                let private: Vec<&str> = (effects[effects_before..].iter())
                    .flat_map(|e| {
                        (e.operations.iter().zip(&e.public))
                            .filter(|(_, p)| p.is_none())
                            .map(|(o, _)| o.as_str())
                    })
                    .collect();
                exports.extend(
                    (functions[before.0..].iter())
                        .filter(|f| !private.contains(&f.name.as_str()))
                        .map(|f| f.name.clone()),
                );
            }
            exports.extend(structs[before.1..].iter().map(|s| s.name.clone()));
            exports.extend(enums[before.2..].iter().map(|e| e.name.clone()));
            exports.extend(traits[before.3..].iter().map(|t| t.name.clone()));
            exports.extend(
                effects[effects_before..]
                    .iter()
                    .map(|e: &EffectDef| e.name.clone()),
            );
            exports.extend(units[units_before..].iter().map(|u| u.name.clone()));
        }
    }
    top_values::read_as_calls(&mut functions, &mut p.errors);
    mut_parameters::lower(
        &mut functions,
        (&mut impls, &mut traits),
        &mut p.errors,
        &mut p.unbuilt,
    );
    if !library {
        lift::lift(&mut functions, &mut structs);
    }
    // A value of the file is a name of its own, which no other module's is.
    let values: HashSet<&str> = (functions.iter())
        .filter_map(|f| value_name(&f.name))
        .collect();
    let mut idents = Vec::new();
    ident_uses(&tokens[after_uses..], None, &mut idents);
    idents.retain(|(name, _)| !values.contains(name.as_str()));
    if p.errors.is_empty() {
        Ok(File {
            functions: share(functions),
            structs: share(structs),
            enums: share(enums),
            traits: share(traits),
            effects,
            units: share(units),
            impls: share(impls),
            withouts,
            derives,
            written: if uses.is_empty() {
                HashSet::new()
            } else {
                let mut written = HashSet::new();
                written_names(&tokens[after_uses..], &mut written);
                written
            },
            idents,
            // The prelude's own items, at line 0, are not looked through.
            floats: tokens.first().is_some_and(|t| t.pos.line != 0)
                && tokens.iter().any(writes_float),
            uses,
            exports,
            qualified: p.qualified,
            unbuilt: p.unbuilt,
            args: Vec::new(),
            abouts: Vec::new(),
            text: None,
            modules: Vec::new(),
        })
    } else {
        // What is not built is reported with the mistakes of the syntax, as
        // the file is not read further.
        p.errors.append(&mut p.unbuilt);
        Err(p.errors)
    }
}

/// Adds every name the tokens write, those in a string's braces among them.
fn written_names(tokens: &[Token], into: &mut HashSet<String>) {
    for token in tokens {
        match &token.tok {
            Tok::Ident(name) => {
                into.insert(name.clone());
            }
            Tok::Number(text) => {
                if let (_, Some(suffix)) = crate::lexer::split_number_suffix(text) {
                    into.insert(suffix.to_string());
                }
            }
            Tok::Interp(pieces) => {
                for piece in pieces {
                    if let Piece::Expr(inner) = piece {
                        written_names(inner, into);
                    }
                }
            }
            _ => {}
        }
    }
}

/// Adds each name the tokens write as a use of a name: those in a string's
/// braces among them, and not one after a `.`, after the word that names an
/// item, or before a `:`. `before` is the token before the first.
fn ident_uses(tokens: &[Token], before: Option<&Tok>, into: &mut Vec<(String, Pos)>) {
    let mut previous = before;
    for (i, token) in tokens.iter().enumerate() {
        match &token.tok {
            Tok::Ident(name) => {
                let named = matches!(
                    previous,
                    Some(
                        Tok::Punct(".")
                            | Tok::Keyword(
                                "fn" | "struct" | "enum" | "trait" | "effect" | "effects"
                            )
                    )
                ) || (previous == Some(&Tok::Ident("type".to_string()))
                    && matches!(
                        tokens.get(i + 1).map(|t| &t.tok),
                        Some(Tok::Punct("=" | "["))
                    ))
                    || (previous == Some(&Tok::Ident("unit".to_string()))
                        && matches!(
                            tokens.get(i + 1).map(|t| &t.tok),
                            Some(Tok::Punct("=") | Tok::Newline | Tok::Eof) | None
                        ));
                let label = matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Punct(":")));
                let hole_call = name == "hole"
                    && previous != Some(&Tok::Punct("."))
                    && matches!(tokens.get(i + 1).map(|t| &t.tok), Some(Tok::Punct("(")));
                let hole_label = {
                    let mut back = i;
                    while back > 0 && tokens[back - 1].tok == Tok::Newline {
                        back -= 1;
                    }
                    back >= 2
                        && tokens[back - 1].tok == Tok::Punct("(")
                        && matches!(&tokens[back - 2].tok, Tok::Ident(n) if n == "hole")
                        && (back < 3 || tokens[back - 3].tok != Tok::Punct("."))
                };
                if !named && !label && !hole_call && !hole_label {
                    into.push((name.clone(), token.pos));
                }
            }
            Tok::Number(text) => {
                if let (_, Some(suffix)) = crate::lexer::split_number_suffix(text) {
                    into.push((suffix.to_string(), token.pos));
                }
            }
            Tok::Interp(pieces) => {
                for piece in pieces {
                    if let Piece::Expr(inner) = piece {
                        ident_uses(inner, None, into);
                    }
                }
            }
            _ => {}
        }
        previous = Some(&token.tok);
    }
}

/// A name and where it is.
type Named = (String, Pos);

/// The name, its place, and the fields a place names, if the expression is
/// one: a field of a name, or of a field of one.
type Element = Option<Box<(Expr, Expr)>>;

/// Maps a compound assignment operator to its arithmetic operator.
fn compound_arith_op(op: &str) -> ArithOp {
    match op {
        "+=" => ArithOp::Add,
        "-=" => ArithOp::Sub,
        "*=" => ArithOp::Mul,
        "/=" => ArithOp::Div,
        _ => unreachable!("compound assignment operator"),
    }
}

/// For an indexed compound assignment `xs[idx] += rhs`, binds any non-trivial
/// index expression once to a synthetic local before the assignment so it is
/// evaluated exactly once and reused for both the read and the write.
fn hoist_compound_index(expr: Expr, at: Element, op_pos: Pos) -> (Vec<Stmt>, Expr, Element) {
    let Some(at_box) = at else {
        return (Vec::new(), expr, None);
    };
    let (of, index) = *at_box;
    let is_trivial = |e: &Expr| matches!(e, Expr::Name { .. } | Expr::Number { .. });
    let mut lead = Vec::new();
    let new_index = match index {
        e if is_trivial(&e) => e,
        Expr::Tuple { items, pos } => {
            let mut new_items = Vec::with_capacity(items.len());
            for (i, item) in items.into_iter().enumerate() {
                if is_trivial(&item) {
                    new_items.push(item);
                } else {
                    let ipos = item.pos();
                    let name = format!("compound@{}:{}.idx{i}", op_pos.line, op_pos.col);
                    lead.push(Stmt::Define {
                        name: name.clone(),
                        pos: ipos,
                        ty: None,
                        var: false,
                        value: item,
                    });
                    new_items.push(Expr::Name { name, pos: ipos });
                }
            }
            Expr::Tuple {
                items: new_items,
                pos,
            }
        }
        other => {
            let ipos = other.pos();
            let name = format!("compound@{}:{}.idx", op_pos.line, op_pos.col);
            lead.push(Stmt::Define {
                name: name.clone(),
                pos: ipos,
                ty: None,
                var: false,
                value: other,
            });
            Expr::Name { name, pos: ipos }
        }
    };
    if lead.is_empty() {
        return (lead, expr, Some(Box::new((of, new_index))));
    }
    let left = match expr {
        Expr::Index { of: eof, pos, .. } => Expr::Index {
            of: eof,
            index: Box::new(new_index.clone()),
            pos,
        },
        other => other,
    };
    (lead, left, Some(Box::new((of, new_index))))
}

fn place(expr: &Expr) -> Option<(String, Pos, Vec<Named>, Element)> {
    if let Expr::Index { of, index, .. } = expr {
        let (name, pos, fields) = match &**of {
            Expr::Name { name, pos } => (name.clone(), *pos, Vec::new()),
            of => {
                let (name, pos, fields, at) = place(of)?;
                if at.is_some() {
                    return None;
                }
                (name, pos, fields)
            }
        };
        return Some((
            name,
            pos,
            fields,
            Some(Box::new(((**of).clone(), (**index).clone()))),
        ));
    }
    place_of_fields(expr).map(|(name, pos, fields)| (name, pos, fields, None))
}

fn place_of_fields(expr: &Expr) -> Option<(String, Pos, Vec<Named>)> {
    match expr {
        Expr::Field { of, name, pos } => match &**of {
            Expr::Name {
                name: root,
                pos: at,
            } => Some((root.clone(), *at, vec![(name.clone(), *pos)])),
            of => {
                let (root, at, mut fields) = place_of_fields(of)?;
                fields.push((name.clone(), *pos));
                Some((root, at, fields))
            }
        },
        _ => None,
    }
}

/// The error for a definition that gives the name `true` or `false`, which
/// are the cases of `bool` wherever they are written. The prelude's `bool`
/// is read at line 0 and defines them.
fn truth_named(name: &str, pos: Pos) -> Result<(), Error> {
    if (name == "true" || name == "false") && pos.line != 0 {
        return Err(Error::new(
            pos,
            format!("`{name}` is a case of `bool`, so nothing else can be named `{name}`"),
        ));
    }
    Ok(())
}

/// The block of a `match` on a `bool` for the case `name`.
fn arm(name: &str, pos: Pos, body: Vec<Stmt>, end: Pos) -> Arm {
    Arm {
        pattern: Pattern::Case {
            qualifier: None,
            name: name.to_string(),
            pos,
            inner: None,
        },
        body,
        end,
    }
}

/// The case of `bool` named `name`, as a statement.
fn truth(name: &str, pos: Pos) -> Vec<Stmt> {
    vec![Stmt::Expr(Expr::Case {
        name: name.to_string(),
        pos,
        payload: None,
    })]
}

/// `not operand`, with `not` at `pos`.
fn negated(pos: Pos, operand: Expr) -> Expr {
    let at = operand.pos();
    Expr::Match(Box::new(Match {
        pos,
        of: operand,
        arms: vec![
            arm("true", at, truth("false", at), at),
            arm("false", at, truth("true", at), at),
        ],
        form: Form::Not,
        checked: None,
    }))
}

/// `left and right` or `left or right`.
fn logic(form: Form, left: Expr, right: Expr) -> Expr {
    let (pos, at) = (left.pos(), right.pos());
    let right = vec![Stmt::Expr(right)];
    let arms = if form == Form::And {
        vec![
            arm("true", at, right, at),
            arm("false", at, truth("false", at), at),
        ]
    } else {
        vec![
            arm("true", at, truth("true", at), at),
            arm("false", at, right, at),
        ]
    };
    Expr::Match(Box::new(Match {
        pos,
        of: left,
        arms,
        form,
        checked: None,
    }))
}

/// Whether a token can start an expression.
fn starts_expression(tok: &Tok) -> bool {
    matches!(
        tok,
        Tok::Ident(_)
            | Tok::Number(_)
            | Tok::Str(_)
            | Tok::Interp(_)
            | Tok::Punct("(" | "[" | "{" | "." | "-")
            | Tok::Keyword("not" | "try" | "if" | "match" | "for" | "loop" | "fn")
    )
}

/// Whether a token can continue an expression that comes before it.
fn continues_expression(tok: &Tok) -> bool {
    matches!(
        tok,
        Tok::Punct(
            "(" | "["
                | "."
                | ".."
                | "+"
                | "-"
                | "*"
                | "/"
                | "%"
                | "@"
                | "^"
                | "=="
                | "!="
                | "<"
                | "<="
                | ">"
                | ">="
        ) | Tok::Keyword("and" | "or")
    )
}

struct Parser<'a> {
    tokens: &'a [Token],
    at: usize,
    errors: Vec<Error>,
    /// Whether the parameters of the function being read may have a range
    /// type with a name for a bound: those of a function that has a body.
    bound_names_allowed: bool,
    /// Where a name is not a bound, which of the places that say so it is, for
    /// the error: none is a type inside another type.
    no_names: Option<NoNames>,
    /// Whether the type read next is the whole type of such a parameter, so
    /// that it may have a name for a bound.
    name_bound_ok: bool,
    /// Whether the type read next is the return type of a function or function
    /// type, where an effect list `<...>` may immediately follow.
    in_return_type: bool,
    /// What is not built yet and was read past, which is not a mistake of
    /// the syntax.
    unbuilt: Vec<Error>,
    /// Whether a `{` after a call opens the body of a construct, as it does
    /// after the value of a `match`, rather than a lambda. Inside
    /// parentheses and braces it opens a lambda again; in an `if` or `match`
    /// head, `fn` and `{ params -> ... }` open a trailing lambda; in a `loop`
    /// header, a `{ ... }` is a trailing lambda only when followed by another
    /// `{`, `|>`, or `invariant`.
    trailing_lambda: TrailingLambda,
    /// Whether the expression read next is the first part of an index, where
    /// `..` begins a piece and is not a range written as a value.
    in_index: bool,
    /// The bindings that take apart the parameters of the function whose
    /// signature was read last that are written as patterns, in order. They
    /// open its body.
    binds: Vec<Stmt>,
    /// The modules a `use` imported itself, each by the name it is written as
    /// and the name the `use` gives it.
    modules: Vec<(String, String)>,
    /// The names written with the name of one of those before them.
    qualified: Vec<Qualified>,
}

/// Whether `{` or `fn` after a call begins a trailing lambda argument.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(super) enum TrailingLambda {
    /// A `{` or `fn` after a call opens a trailing lambda.
    Allow,
    /// A `{` opens the body of an enclosing construct (contracts, `decreases`, `invariant`).
    Deny,
    /// Inside `if <cond> { body }` or `match <scrutinee> { arms }`: `fn` and
    /// `{ params -> ... }` open a trailing lambda, while a bare `{ ... }`
    /// without `->` opens the construct's body.
    Header,
    /// Inside `loop x in <head> { body }`: `fn` always opens a trailing lambda,
    /// and `{ ... }` opens a trailing lambda only when followed by another `{`
    /// on the same line, or by `|>` or `invariant` (possibly across newlines).
    LoopHeader,
}

impl Parser<'_> {
    fn tok(&self) -> &Tok {
        &self.tokens[self.at].tok
    }

    fn pos(&self) -> Pos {
        self.tokens[self.at].pos
    }

    fn next_tok(&self) -> &Tok {
        let next = (self.at + 1).min(self.tokens.len() - 1);
        &self.tokens[next].tok
    }

    /// The token `by` places after the current one, or the last.
    fn peek(&self, by: usize) -> &Tok {
        let at = (self.at + by).min(self.tokens.len() - 1);
        &self.tokens[at].tok
    }

    /// The token at index `at`, or the last.
    fn tok_at(&self, at: usize) -> &Tok {
        &self.tokens[at.min(self.tokens.len() - 1)].tok
    }

    fn bump(&mut self) {
        self.at += 1;
    }

    fn skip_newlines(&mut self) {
        while self.tok() == &Tok::Newline {
            self.bump();
        }
    }

    fn expected(&self, what: &str, found: &Tok) -> Error {
        Error::new(
            self.pos(),
            format!("expected {what}, found {}", found.describe()),
        )
    }

    fn expect_punct(&mut self, p: &'static str, what: &str) -> Result<(), Error> {
        if self.tok() == &Tok::Punct(p) {
            self.bump();
            Ok(())
        } else {
            Err(self.expected(what, self.tok()))
        }
    }

    fn ident(&mut self, what: &str) -> Result<(String, Pos), Error> {
        let pos = self.pos();
        match self.tok() {
            Tok::Ident(name) => {
                let name = name.clone();
                self.bump();
                Ok((name, pos))
            }
            tok => Err(self.expected(what, tok)),
        }
    }

    /// Parses an enum case name: an identifier, or one of `fn`, `match`,
    /// `for`, `loop` when written as a case name (in an enum definition or
    /// after `.`).
    pub(super) fn case_name(&mut self, what: &str) -> Result<(String, Pos), Error> {
        let pos = self.pos();
        match self.tok() {
            Tok::Ident(name) => {
                let name = name.clone();
                self.bump();
                Ok((name, pos))
            }
            Tok::Keyword(w @ ("fn" | "match" | "for" | "loop")) => {
                let name = (*w).to_string();
                self.bump();
                Ok((name, pos))
            }
            tok => Err(self.expected(what, tok)),
        }
    }

    /// Parses a name that a definition gives, which is not `true` or
    /// `false` outside the prelude.
    fn defined(&mut self, what: &str) -> Result<(String, Pos), Error> {
        let pos = self.pos();
        if let Tok::Ident(name) = self.tok() {
            truth_named(name, pos)?;
        }
        self.ident(what)
    }

    /// Skips the tokens of a definition that holds a mistake, from its
    /// first token to the next token outside any bracket that starts a line
    /// at its first column. A brace, `requires`, or `ensures` there belongs
    /// to the definition before it, as a line break before them does not
    /// end it.
    fn skip_item(&mut self, from: usize) {
        self.at = from;
        let mut depth = 0usize;
        loop {
            match self.tok() {
                Tok::Eof => return,
                Tok::Newline if depth == 0 => {
                    self.skip_newlines();
                    let continues = matches!(
                        self.tok(),
                        Tok::Punct("{" | "}") | Tok::Keyword("requires" | "ensures")
                    );
                    if self.pos().col == 1 && !continues {
                        return;
                    }
                    continue;
                }
                Tok::Punct("(" | "[" | "{") => depth += 1,
                Tok::Punct(")" | "]" | "}") => depth = depth.saturating_sub(1),
                _ => {}
            }
            self.bump();
        }
    }

    /// Skips the tokens of a statement that holds a mistake, up to the line
    /// break or `}` that ends it. Gives whether one was found before the end
    /// of the file.
    ///
    /// A `}` with no `{` open in the statement closes the block, even inside
    /// a bracket the statement left open, so that a missing `)` is not also
    /// reported as a missing `}`.
    fn skip_statement(&mut self, from: usize) -> bool {
        self.at = from;
        let mut open: Vec<&str> = Vec::new();
        loop {
            match self.tok() {
                Tok::Eof => return false,
                Tok::Newline if open.is_empty() => return true,
                Tok::Punct("}") if !open.contains(&"{") => return true,
                Tok::Punct(p @ ("(" | "[" | "{")) => open.push(p),
                Tok::Punct(p @ (")" | "]" | "}")) => {
                    let opener = match *p {
                        ")" => "(",
                        "]" => "[",
                        _ => "{",
                    };
                    if let Some(i) = open.iter().rposition(|o| *o == opener) {
                        open.truncate(i);
                    }
                }
                _ => {}
            }
            self.bump();
        }
    }

    /// Parses a `use` line and the line break after it: the module's name,
    /// then the names taken from it in parentheses.
    fn use_line(&mut self) -> Result<Use, Error> {
        let pos = self.pos();
        self.bump();
        let mut module = vec![self.ident("the name of a module")?];
        while self.tok() == &Tok::Punct(".") {
            self.bump();
            module.push(self.ident("a name after `.`")?);
        }
        let mut alias = None;
        if self.tok() == &Tok::Keyword("as") {
            self.bump();
            alias = Some(self.ident("a name for the module")?);
        }
        let mut names = Vec::new();
        let listed = self.tok() == &Tok::Punct("(");
        if listed {
            self.bump();
            loop {
                self.skip_newlines();
                if self.tok() == &Tok::Punct(")") {
                    break;
                }
                let (name, at) = self.ident("a name to import or `)`")?;
                let mut alias = None;
                if self.tok() == &Tok::Keyword("as") {
                    self.bump();
                    alias = Some(self.ident("the name to give it")?);
                }
                names.push(Listed {
                    name,
                    pos: at,
                    alias,
                });
                self.skip_newlines();
                match self.tok() {
                    Tok::Punct(",") => self.bump(),
                    Tok::Punct(")") => {}
                    tok => return Err(self.expected("`,` or `)`", tok)),
                }
            }
            self.bump();
        }
        match self.tok() {
            Tok::Newline | Tok::Eof => {}
            tok => return Err(self.expected("a line break", tok)),
        }
        Ok(Use {
            pos,
            module,
            alias,
            listed,
            names,
        })
    }

    /// The error for a definition other than a function.
    fn item(&self) -> Error {
        let pos = self.pos();
        let feature = match self.tok() {
            Tok::Keyword("pub") => "`pub`",
            Tok::Keyword("effect") => "declaring an effect",
            Tok::Keyword("derive") => "`derive`",
            Tok::Ident(_) => "a definition other than a function",
            tok => return self.expected("a definition", tok),
        };
        Error::unsupported(pos, feature)
    }

    /// Parses the type parameters in brackets after a name, if there are
    /// any.
    fn generics(&mut self) -> Result<Vec<Generic>, Error> {
        let mut generics = Vec::new();
        if self.tok() != &Tok::Punct("[") {
            return Ok(generics);
        }
        self.bump();
        self.skip_newlines();
        loop {
            let out = if self.tok() == &Tok::Keyword("out") {
                let at = self.pos();
                self.bump();
                Some(at)
            } else {
                None
            };
            let (name, pos) = self.defined("a type parameter")?;
            let bound = if self.tok() == &Tok::Punct(":") {
                self.bump();
                Some(self.ty()?)
            } else {
                None
            };
            let default = if self.tok() == &Tok::Punct("=") {
                self.bump();
                Some(self.ty()?)
            } else {
                None
            };
            generics.push(Generic {
                name,
                pos,
                out,
                bound,
                default,
            });
            self.skip_newlines();
            match self.tok() {
                Tok::Punct(",") => {
                    self.bump();
                    self.skip_newlines();
                    if self.tok() == &Tok::Punct("]") {
                        break;
                    }
                }
                Tok::Punct("]") => break,
                tok => return Err(self.expected("`,` or `]`", tok)),
            }
        }
        self.bump();
        Ok(generics)
    }

    /// What the caller owes for the parameters that have a range type with a
    /// name for a bound: a parameter of range `a..n` is below `n`, and one of
    /// range `m..b` is at least `m`. None when a name is not a parameter.
    fn bounds_owed(&mut self, params: &[Param]) -> Option<Vec<Expr>> {
        let mut owed = Vec::new();
        let mut named = true;
        for p in params {
            let Some((first, end)) = &p.ty.range else {
                continue;
            };
            let pos = p.ty.pos;
            let name = |n: &str| Expr::Name {
                name: n.to_string(),
                pos,
            };
            for bound in [first, end] {
                if let Some(n) = bound.named()
                    && (n == p.name || !params.iter().any(|q| q.name == n))
                {
                    self.errors.push(
                        Error::new(
                            pos,
                            format!(
                                "`{n}` is not a parameter of this function, and a bound is one"
                            ),
                        )
                        .with_fix("write the bound as a number, or take it as another parameter"),
                    );
                    named = false;
                }
            }
            if let Some(held) = first.expr(pos) {
                owed.push(compared(held, "<=", name(&p.name), pos));
            }
            if let Some(held) = end.expr(pos) {
                owed.push(compared(name(&p.name), "<", held, pos));
            }
        }
        named.then_some(owed)
    }

    /// What the function owes for a result that has a range type with a name
    /// for a bound: a result of range `a..n` is below `n`, and one of range
    /// `m..b` is at least `m`. A result that is not named is given a name
    /// for the clause to be about. None when a name is not a parameter.
    fn result_owed(
        &mut self,
        params: &[Param],
        result: Option<&Type>,
        result_name: &mut Option<(String, Pos)>,
    ) -> Option<Vec<Expr>> {
        let Some((first, end)) = result.and_then(|t| t.range.as_ref()) else {
            return Some(Vec::new());
        };
        let pos = result.map_or(Pos::START, |t| t.pos);
        let named = result_name.as_ref().map(|(n, _)| n.clone());
        let mut result_is = named.unwrap_or_else(|| {
            let mut name = "result".to_string();
            while params.iter().any(|q| q.name == name) {
                name.push('@');
            }
            name
        });
        if result_name.is_none() {
            *result_name = Some((std::mem::take(&mut result_is), pos));
        }
        let given = result_name.as_ref().map(|(n, _)| n.clone())?;
        let name = |n: &str| Expr::Name {
            name: n.to_string(),
            pos,
        };
        let mut owed = Vec::new();
        let mut all_named = true;
        for bound in [first, end] {
            if let Some(n) = bound.named()
                && (n == given || !params.iter().any(|q| q.name == n))
            {
                self.errors.push(
                    Error::new(
                        pos,
                        format!("`{n}` is not a parameter of this function, and a bound is one"),
                    )
                    .with_fix("write the bound as a number, or take it as a parameter"),
                );
                all_named = false;
            }
        }
        if let Some(held) = first.expr(pos) {
            owed.push(compared(held, "<=", name(&given), pos));
        }
        if let Some(held) = end.expr(pos) {
            owed.push(compared(name(&given), "<", held, pos));
        }
        all_named.then_some(owed)
    }

    /// Parses the value of a default.
    fn default(&mut self) -> Result<Expr, Error> {
        self.expr()
    }

    /// Parses a tuple pattern where a name is introduced: a parameter, or
    /// the name of a `loop`. Its parts are names, `mut` and a name, and
    /// tuples of these, as these always match.
    fn binder(&mut self) -> Result<Pattern, Error> {
        match self.tok() {
            Tok::Ident(name) if name != "true" && name != "false" => self.pattern(),
            Tok::Keyword("mut") => self.pattern(),
            Tok::Punct("(") => {
                let pos = self.pos();
                let items = self.list(Self::binder)?;
                match items.len() {
                    0 => Err(Error::new(pos, "expected a pattern, found `()`")),
                    1 => Err(Error::unsupported(pos, "one pattern in parentheses")),
                    _ => Ok(Pattern::Tuple { pos, items }),
                }
            }
            _ => Err(Error::new(
                self.pos(),
                "this pattern may not match, so it cannot stand where a name is introduced, and is written in a `match`",
            )),
        }
    }

    /// Reads `take` before a type, if it is there.
    fn taking(&mut self) -> bool {
        let take = self.tok() == &Tok::Keyword("take");
        if take {
            self.bump();
        }
        take
    }

    /// Parses a type, and for a function type whether each of its parameters
    /// is marked `take` and `mut`.
    fn ty_taking(&mut self) -> Result<(Type, Marks, Effects), Error> {
        if self.tok() == &Tok::Keyword("fn") {
            return self.function_type(true);
        }
        Ok((self.ty()?, (Vec::new(), Vec::new()), Vec::new()))
    }

    /// Reads an array type from its `[`: the size in brackets, or a size for
    /// each axis of a matrix, and the type of its elements. A size is a whole
    /// number, or `+`, `-` and `*` of whole numbers, in brackets or not, as a
    /// size that is a name is once the copy of the item it belongs to has the
    /// number put in; the arithmetic is exact. Any other size is not built, and the type it gives then holds
    /// the names the sizes write and the type of the elements.
    fn array_type(&mut self, pos: Pos) -> Result<Type, Error> {
        if let Some((sizes, read)) = self.array_sizes(pos)? {
            for _ in 0..read {
                self.bump();
            }
            let element = self.ty()?;
            return Ok(Type {
                name: ARRAY.to_string(),
                pos,
                args: vec![element],
                function: false,
                range: None,
                statement: None,
                sizes,
                param_names: Vec::new(),
                unit: None,
            });
        }
        self.unbuilt.push(Error::unsupported(pos, "an array type"));
        self.bump();
        let mut args = Vec::new();
        let mut depth = 1;
        while depth > 0 {
            match self.tok() {
                Tok::Eof | Tok::Newline => return Err(self.expected("`]`", self.tok())),
                Tok::Punct("[") => depth += 1,
                Tok::Punct("]") => depth -= 1,
                Tok::Ident(name) => args.push(Type {
                    name: name.clone(),
                    pos: self.pos(),
                    args: Vec::new(),
                    function: false,
                    range: None,
                    statement: None,
                    sizes: Vec::new(),
                    param_names: Vec::new(),
                    unit: None,
                }),
                _ => {}
            }
            self.bump();
        }
        args.push(self.ty()?);
        Ok(Type {
            name: UNBUILT.to_string(),
            pos,
            args,
            function: false,
            range: None,
            statement: None,
            sizes: Vec::new(),
            param_names: Vec::new(),
            unit: None,
        })
    }

    /// The sizes of an array type whose `[` is the token at hand, one for an
    /// array and one for each axis of a matrix, separated by commas, when each
    /// is either a single binding name or whole numbers and `+`, `-`, `*`, `/`,
    /// `%` and brackets alone, with how many tokens the sizes and their `[`
    /// and `]` take.
    fn array_sizes(&self, pos: Pos) -> Result<Option<(Vec<ArraySize>, usize)>, Error> {
        let mut read = 1;
        let mut sizes = Vec::new();
        loop {
            if let Tok::Ident(name) = self.peek(read)
                && let Tok::Punct(end @ ("]" | ",")) = self.peek(read + 1)
            {
                sizes.push(ArraySize::Var(name.clone()));
                read += 2;
                if *end == "]" {
                    return Ok(Some((sizes, read)));
                }
                continue;
            }
            let mut parts: Vec<&Tok> = Vec::new();
            let mut depth = 0usize;
            let end = loop {
                let t = self.peek(read + parts.len());
                match t {
                    Tok::Punct(p @ ("]" | ",")) if depth == 0 => break *p,
                    Tok::Punct("(") => depth += 1,
                    Tok::Punct(")") if depth > 0 => depth -= 1,
                    Tok::Number(_) | Tok::Punct("+" | "-" | "*" | "/" | "%") => {}
                    _ => return Ok(None),
                }
                parts.push(t);
            };
            let Some(size) = Self::array_size(&parts, pos)? else {
                return Ok(None);
            };
            sizes.push(ArraySize::Const(size));
            read += parts.len() + 1;
            if end == "]" {
                return Ok(Some((sizes, read)));
            }
        }
    }

    /// The size the tokens of one size of an array type write, when they are
    /// whole numbers and `+`, `-`, `*` and brackets alone.
    fn array_size(parts: &[&Tok], pos: Pos) -> Result<Option<u64>, Error> {
        let mut at = 0;
        let value = match size_sum(parts, &mut at) {
            Ok(value) if at == parts.len() => value,
            Ok(_) | Err(None) => return Ok(None),
            Err(Some(message)) => return Err(Error::new(pos, message)),
        };
        let written = written_size(parts);
        match u64::try_from(value) {
            Ok(length) => Ok(Some(length)),
            Err(_) if value < 0 => Err(Error::new(
                pos,
                format!(
                    "the size of an array is a `Nat`, and `{written}` is {value}, which is below zero"
                ),
            )),
            Err(_) => Err(Error::new(
                pos,
                format!("the size `{written}` needs more than 64 bits, which is not built yet"),
            )),
        }
    }

    /// The position immediately after the previous token (on the same line),
    /// used to require `<unit>` annotations to be attached without whitespace.
    fn prev_end_pos(&self) -> Option<Pos> {
        let prev = self.tokens.get(self.at.checked_sub(1)?)?;
        let len = match &prev.tok {
            Tok::Ident(s) | Tok::Number(s) => s.len(),
            Tok::Punct(s) => s.len(),
            _ => return None,
        };
        Some(Pos {
            line: prev.pos.line,
            col: prev.pos.col + len,
        })
    }

    /// Parses a type: a name, and the types in brackets after it, if any.
    fn ty(&mut self) -> Result<Type, Error> {
        let pos = self.pos();
        let names = std::mem::take(&mut self.name_bound_ok);
        let in_return_type = std::mem::take(&mut self.in_return_type);
        match self.tok() {
            Tok::Ident(name) => {
                let mut name = name.clone();
                self.bump();
                // `a.size..b` is a range bound only when `..` follows it;
                // otherwise `a.b` is a type of an imported module.
                let is_range = self.tok() == &Tok::Punct("..")
                    || (self.tok() == &Tok::Punct(".")
                        && matches!(
                            self.tokens.get(self.at + 2).map(|t| &t.tok),
                            Some(Tok::Punct(".."))
                        ));
                if is_range {
                    let first = self.name_bound(name, pos)?;
                    return self.range_type(pos, names, in_return_type, Some(first));
                }
                if self.tok() == &Tok::Punct(".") {
                    self.bump();
                    let (member, member_pos) = self.ident("a type's name")?;
                    name = self.qualify_type(name, pos, member, member_pos);
                }
                let mut args = Vec::new();
                if self.tok() == &Tok::Punct("[") {
                    self.bump();
                    args = self.types()?;
                }
                let unit = if args.is_empty()
                    && let Some(end_pos) = self.prev_end_pos()
                {
                    self.parse_unit_annotation(
                        end_pos,
                        units::is_numeric_type_name(&name),
                        in_return_type,
                    )?
                } else {
                    None
                };
                Ok(Type {
                    name,
                    pos,
                    args,
                    function: false,
                    range: None,
                    statement: None,
                    sizes: Vec::new(),
                    param_names: Vec::new(),
                    unit,
                })
            }
            Tok::Number(_) | Tok::Punct("-") => self.range_type(pos, names, in_return_type, None),
            Tok::Punct("[") => self.array_type(pos),
            Tok::Keyword("fn") => Ok(self.function_type(false)?.0),
            Tok::Punct("(") => self.tuple_type(pos),
            tok => Err(self.expected("a type", tok)),
        }
    }

    /// Parses a range type, `a..b`, whose bounds are numbers written out, or
    /// the name of a parameter where `names` says one may be. `first` is the
    /// first bound if it was read already.
    fn range_type(
        &mut self,
        pos: Pos,
        names: bool,
        in_return_type: bool,
        first: Option<Bound>,
    ) -> Result<Type, Error> {
        let first = match first {
            Some(first) => first,
            None => self.range_bound()?,
        };
        if self.tok() != &Tok::Punct("..") {
            let tok = self.tok().clone();
            return Err(self.expected("`..` after the first bound of a range", &tok));
        }
        self.bump();
        let end = self.range_bound()?;
        if matches!(self.tok(), Tok::Punct("+" | "-" | "*" | "(")) {
            return Err(Error::new(
                pos,
                "a bound is a whole number, a name, or the `size` of a name",
            )
            .with_fix("bind the number to a name first, and write the name"));
        }
        let unit = if let Some(end_pos) = self.prev_end_pos() {
            self.parse_unit_annotation(end_pos, true, in_return_type)?
        } else {
            None
        };
        match (&first, &end) {
            (Bound::Number(min), Bound::Number(end)) => {
                if end.checked_sub(1).is_none_or(|max| max < min - 1) {
                    return Err(Error::new(
                        pos,
                        "a range ends where it begins or after it, so `a..b` has `b` at least `a`",
                    ));
                }
            }
            _ if !names => {
                let (what, fix) = match self.no_names {
                    Some(NoNames::Field) => (
                        "the type of a field",
                        "write the bound as a number, or say what holds between two fields with a proof field",
                    ),
                    Some(NoNames::Var) => (
                        "the type of a `mut`, which can change",
                        "write the bound as a number, or bind the value with `=`",
                    ),
                    None => ("a type inside another type", "write the bound as a number"),
                };
                self.errors.push(
                    Error::new(pos, format!("a name is not a bound in {what}")).with_fix(fix),
                );
                return Ok(Type {
                    name: UNBUILT.to_string(),
                    pos,
                    args: Vec::new(),
                    function: false,
                    range: None,
                    statement: None,
                    sizes: Vec::new(),
                    param_names: Vec::new(),
                    unit: None,
                });
            }
            _ => {}
        }
        Ok(Type {
            name: RANGE.to_string(),
            pos,
            args: Vec::new(),
            function: false,
            range: Some((first, end)),
            statement: None,
            sizes: Vec::new(),
            param_names: Vec::new(),
            unit,
        })
    }

    /// The bound that begins with the name just read: the name, or its `size`
    /// when `.size` follows. A bound is nothing else, and is not worked out.
    fn name_bound(&mut self, name: String, pos: Pos) -> Result<Bound, Error> {
        let refused = || {
            Error::new(
                pos,
                "a bound is a whole number, a name, or the `size` of a name",
            )
            .with_fix("bind the number to a name first, and write the name")
        };
        if self.tok() != &Tok::Punct(".") {
            return Ok(Bound::Name(name));
        }
        self.bump();
        match self.tok() {
            Tok::Ident(field) if field == "size" => {
                self.bump();
                Ok(Bound::Size(name))
            }
            _ => Err(refused()),
        }
    }

    /// Parses a bound of a range type: a whole number, with its `-` if it
    /// has one directly before it, or a name.
    fn range_bound(&mut self) -> Result<Bound, Error> {
        let pos = self.pos();
        if let Tok::Ident(name) = self.tok() {
            let name = name.clone();
            self.bump();
            return self.name_bound(name, pos);
        }
        let negative = self.tok() == &Tok::Punct("-");
        if negative {
            self.bump();
        }
        let Tok::Number(text) = self.tok().clone() else {
            let tok = self.tok().clone();
            return Err(self.expected("a whole number or a name as a bound of a range", &tok));
        };
        self.bump();
        match self.number_pattern(text, negative, pos)? {
            Pattern::Number {
                magnitude,
                negative,
                ..
            } if magnitude <= i128::MAX as u128 => Ok(Bound::Number(if negative {
                -(magnitude as i128)
            } else {
                magnitude as i128
            })),
            _ => Err(Error::new(pos, "a bound of a range is a whole number")),
        }
    }

    /// Parses the items of a tuple, separated by commas, from its `(`
    /// through its `)`. There may be none.
    fn list<T>(&mut self, item: fn(&mut Self) -> Result<T, Error>) -> Result<Vec<T>, Error> {
        self.list_until(")", item)
    }

    /// Parses items separated by commas, from the bracket that opens them
    /// through the `close` that ends them. There may be none.
    fn list_until<T>(
        &mut self,
        close: &'static str,
        item: fn(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        let trailing_lambda = std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Allow);
        let items = self.list_items(close, item);
        self.trailing_lambda = trailing_lambda;
        items
    }

    fn list_items<T>(
        &mut self,
        close: &'static str,
        item: fn(&mut Self) -> Result<T, Error>,
    ) -> Result<Vec<T>, Error> {
        self.bump();
        self.skip_newlines();
        let mut items = Vec::new();
        if self.tok() == &Tok::Punct(close) {
            self.bump();
            return Ok(items);
        }
        loop {
            items.push(item(self)?);
            self.skip_newlines();
            match self.tok() {
                Tok::Punct(",") => {
                    self.bump();
                    self.skip_newlines();
                    // A list written out may end with a comma.
                    if close == "]" && self.tok() == &Tok::Punct("]") {
                        break;
                    }
                }
                Tok::Punct(c) if *c == close => break,
                tok => return Err(self.expected(&format!("`,` or `{close}`"), tok)),
            }
        }
        self.bump();
        Ok(items)
    }

    /// Parses types separated by commas, after a `[`, through the `]`.
    fn types(&mut self) -> Result<Vec<Type>, Error> {
        let mut types = Vec::new();
        self.skip_newlines();
        loop {
            types.push(self.type_or_statement()?);
            self.skip_newlines();
            match self.tok() {
                Tok::Punct(",") => {
                    self.bump();
                    self.skip_newlines();
                    if self.tok() == &Tok::Punct("]") {
                        break;
                    }
                }
                Tok::Punct("]") => break,
                tok => return Err(self.expected("`,` or `]`", tok)),
            }
        }
        self.bump();
        Ok(types)
    }

    /// Parses a statement and the line break or `}` after it, and adds it
    /// to the block. A `with` passes the rest of the block to a call.
    fn statement_into(&mut self, block: &mut Block) -> Result<(), Error> {
        match self.statement_line()? {
            Line::With(wrapper) => block.wrap(*wrapper),
            Line::Stmt(stmt) => block.inner.push(*stmt),
            Line::Stmts(stmts) => block.inner.extend(stmts),
        }
        Ok(())
    }

    fn statement_line(&mut self) -> Result<Line, Error> {
        let line = if self.tok() == &Tok::Keyword("with") {
            Line::With(Box::new(self.with()?))
        } else {
            self.statement()?
        };
        match self.tok() {
            Tok::Newline | Tok::Punct("}") => Ok(line),
            tok if continues_expression(tok) => Err(self.continuation()),
            tok => Err(self.expected("a line break or `}`", tok)),
        }
    }

    fn statement(&mut self) -> Result<Line, Error> {
        let pos = self.pos();
        match self.tok() {
            Tok::Ident(name) => match self.next_tok() {
                Tok::Punct("=" | ":") => {
                    let name = name.clone();
                    truth_named(&name, pos)?;
                    self.bump();
                    Ok(Line::Stmt(Box::new(self.definition(name, pos, false)?)))
                }
                Tok::Punct(op @ ("+=" | "-=" | "*=" | "/=")) => {
                    let op = compound_arith_op(op);
                    let name = name.clone();
                    truth_named(&name, pos)?;
                    self.bump();
                    let op_pos = self.pos();
                    self.bump();
                    self.skip_newlines();
                    let right = self.expr()?;
                    let value = Expr::Arith {
                        op,
                        left: Box::new(Expr::Name {
                            name: name.clone(),
                            pos,
                        }),
                        right: Box::new(right),
                        op_pos,
                    };
                    Ok(Line::Stmt(Box::new(Stmt::Define {
                        name,
                        pos,
                        ty: None,
                        var: false,
                        value,
                    })))
                }
                _ => {
                    let expr = self.expr()?;
                    if self.tok() == &Tok::Punct("=")
                        && let Some((name, pos, fields, at)) = place(&expr)
                    {
                        self.bump();
                        let value = self.expr()?;
                        return Ok(Line::Stmt(Box::new(Stmt::Assign {
                            name,
                            pos,
                            fields,
                            at,
                            value,
                        })));
                    }
                    if let Tok::Punct(op @ ("+=" | "-=" | "*=" | "/=")) = self.tok()
                        && let Some((name, pos, fields, at)) = place(&expr)
                    {
                        let op = compound_arith_op(op);
                        let op_pos = self.pos();
                        self.bump();
                        self.skip_newlines();
                        let right = self.expr()?;
                        let (mut lead, left, at) = hoist_compound_index(expr, at, op_pos);
                        let value = Expr::Arith {
                            op,
                            left: Box::new(left),
                            right: Box::new(right),
                            op_pos,
                        };
                        let assign = Stmt::Assign {
                            name,
                            pos,
                            fields,
                            at,
                            value,
                        };
                        if lead.is_empty() {
                            return Ok(Line::Stmt(Box::new(assign)));
                        }
                        lead.push(assign);
                        return Ok(Line::Stmts(lead));
                    }
                    Ok(Line::Stmt(Box::new(Stmt::Expr(expr))))
                }
            },
            Tok::Keyword("mut") => {
                self.bump();
                let (name, pos) = self.defined("the name of the `mut`")?;
                Ok(Line::Stmt(Box::new(self.definition(name, pos, true)?)))
            }
            Tok::Punct("(") => Ok(Line::Stmt(Box::new(self.tuple_statement()?))),
            Tok::Keyword("break") => {
                self.bump();
                Ok(Line::Stmt(Box::new(Stmt::Expr(Expr::Break { pos }))))
            }
            Tok::Keyword("return") => {
                self.bump();
                let value = match self.tok() {
                    Tok::Newline | Tok::Punct("}") | Tok::Eof => None,
                    _ => Some(Box::new(self.expr()?)),
                };
                Ok(Line::Stmt(Box::new(Stmt::Expr(Expr::Return {
                    value,
                    pos,
                }))))
            }
            tok if starts_expression(tok) => Ok(Line::Stmt(Box::new(Stmt::Expr(self.expr()?)))),
            tok => Err(self.expected("a statement", tok)),
        }
    }

    /// Parses the rest of a definition, from the `:` or `=` after its name.
    fn definition(&mut self, name: String, pos: Pos, var: bool) -> Result<Stmt, Error> {
        let mut ty = None;
        if self.tok() == &Tok::Punct(":") {
            self.bump();
            // A name that cannot change is a bound of a binding's type, and a
            // `mut` can change.
            let proof = (!var).then(|| self.param_statement_type()).flatten();
            let written = match proof {
                Some(statement) => Ok(statement),
                None => {
                    self.name_bound_ok = !var && self.tok() != &Tok::Keyword("fn");
                    self.no_names = var.then_some(NoNames::Var);
                    let written = self.ty();
                    self.name_bound_ok = false;
                    self.no_names = None;
                    written
                }
            };
            ty = Some(written?);
        }
        self.expect_punct("=", "`=`")?;
        let value = self.expr()?;
        Ok(Stmt::Define {
            name,
            pos,
            ty,
            var,
            value,
        })
    }

    /// The error for a token that would continue an expression, which the
    /// compiler does not build yet.
    fn continuation(&self) -> Error {
        let pos = self.pos();
        match self.tok() {
            Tok::Punct("(") => Error::unsupported(pos, "calling what this gives"),
            tok => Error::unsupported(pos, &format!("the operator {}", tok.describe())),
        }
    }

    /// Parses an expression, with its operators grouped as the precedence
    /// table in `knowledge/grammar.md` says.
    fn expr(&mut self) -> Result<Expr, Error> {
        let in_index = std::mem::replace(&mut self.in_index, false);
        let expr = self.expr_inside();
        self.in_index = in_index;
        expr
    }

    fn expr_inside(&mut self) -> Result<Expr, Error> {
        let expr = self.fallback()?;
        if continues_expression(self.tok()) {
            return Err(self.continuation());
        }
        Ok(expr)
    }

    /// Parses operands joined by `|>`, which groups to the left and pipes the
    /// left side as the first positional argument of the call on the right.
    /// A leading `try` directly before a pipeline wraps the entire pipeline
    /// (`try a |> f() |> g()` means `try (a |> f() |> g())`), while a leading
    /// `try` not followed by `|>` binds to its operand as usual (`try a + b`
    /// means `(try a) + b`).
    pub(super) fn pipe(&mut self) -> Result<Expr, Error> {
        let left = if self.tok() == &Tok::Keyword("try") {
            let pos = self.pos();
            self.bump();
            let first = self.operand()?;
            if self.pipe_follows() {
                let piped = self.pipe_rest(first)?;
                return Ok(split(pos, piped));
            }
            self.either_from(split(pos, first))?
        } else {
            self.either()?
        };
        self.pipe_rest(left)
    }

    /// Parses any `|> [try] call` stages continuing from `left`.
    pub(super) fn pipe_rest(&mut self, mut left: Expr) -> Result<Expr, Error> {
        while self.pipe_follows() {
            self.skip_newlines();
            let op_pos = self.pos();
            self.bump();
            self.skip_newlines();
            let try_pos = if self.tok() == &Tok::Keyword("try") {
                let pos = self.pos();
                self.bump();
                Some(pos)
            } else {
                None
            };
            let right = self.either()?;
            let Expr::Call(mut call) = right else {
                return Err(Error::new(
                    right.pos(),
                    "`|>` pipes into a function call, not this expression",
                )
                .with_fix("write a call with parentheses on the right of `|>`, as `x |> f()`"));
            };
            if let Some(spread_pos) = call.base().and_then(|a| a.spread) {
                return Err(Error::new(spread_pos, "cannot pipe into a struct update"));
            }
            call.args.insert(
                0,
                Arg {
                    name: None,
                    value: left,
                    after: false,
                    mutable: None,
                    given_back: false,
                    keeps: false,
                    take: None,
                    written: false,
                    piped: Some(op_pos),
                    spread: None,
                },
            );
            let call = Expr::Call(call);
            left = match try_pos {
                Some(pos) => split(pos, call),
                None => call,
            };
        }
        Ok(left)
    }

    /// Whether `{` or `fn` at the current position begins a trailing lambda
    /// argument rather than the body of an enclosing construct.
    pub(super) fn trailing_lambda_follows(&self) -> bool {
        match self.trailing_lambda {
            TrailingLambda::Allow => matches!(self.tok(), Tok::Punct("{") | Tok::Keyword("fn")),
            TrailingLambda::Deny => false,
            TrailingLambda::Header => match self.tok() {
                Tok::Keyword("fn") => true,
                Tok::Punct("{") => self.brace_lambda_has_params_at(self.at + 1),
                _ => false,
            },
            TrailingLambda::LoopHeader => match self.tok() {
                Tok::Keyword("fn") => true,
                Tok::Punct("{") => self.loop_header_brace_is_lambda(),
                _ => false,
            },
        }
    }

    /// In a `loop x in <head> { body }` header, a `{ ... }` after a call is a
    /// trailing lambda only when another `{` immediately follows its matching
    /// `}`, or `|>` / `invariant` follows (possibly across line breaks).
    fn loop_header_brace_is_lambda(&self) -> bool {
        let mut depth = 0usize;
        let mut i = self.at;
        let after = loop {
            match self.tokens.get(i).map(|t| &t.tok) {
                Some(Tok::Punct("{")) => depth += 1,
                Some(Tok::Punct("}")) => {
                    depth -= 1;
                    if depth == 0 {
                        break i + 1;
                    }
                }
                None | Some(Tok::Eof) => return false,
                _ => {}
            }
            i += 1;
        };
        if matches!(
            self.tokens.get(after).map(|t| &t.tok),
            Some(Tok::Punct("{"))
        ) {
            return true;
        }
        let mut next = after;
        while matches!(self.tokens.get(next).map(|t| &t.tok), Some(Tok::Newline)) {
            next += 1;
        }
        matches!(
            self.tokens.get(next).map(|t| &t.tok),
            Some(Tok::Punct("|>"))
        ) || matches!(
            self.tokens.get(next).map(|t| &t.tok),
            Some(Tok::Ident(name)) if name == "invariant"
        )
    }

    /// Parses operands joined by `??`, which groups to the right at lowest
    /// binary precedence (below `|>`) and evaluates its right side lazily when
    /// `Try.split` of its left side stops.
    pub(super) fn fallback(&mut self) -> Result<Expr, Error> {
        let left = self.pipe()?;
        self.fallback_rest(left)
    }

    /// Parses a trailing `?? rhs` continuing from `left`.
    pub(super) fn fallback_rest(&mut self, left: Expr) -> Result<Expr, Error> {
        if self.tok() != &Tok::Punct("??") {
            return Ok(left);
        }
        let op_pos = self.pos();
        self.bump();
        self.skip_newlines();
        let right = match self.tok() {
            Tok::Keyword("break") => {
                let pos = self.pos();
                self.bump();
                Expr::Break { pos }
            }
            Tok::Keyword("return") => {
                let pos = self.pos();
                self.bump();
                let value = match self.tok() {
                    Tok::Newline | Tok::Punct("}" | ")" | "]" | ",") | Tok::Eof => None,
                    _ => Some(Box::new(self.expr()?)),
                };
                Expr::Return { value, pos }
            }
            _ => self.fallback()?,
        };
        Ok(effects_with_and_try::fallback(op_pos, left, right))
    }

    /// Whether `|>` follows, on this line or after line breaks.
    fn pipe_follows(&self) -> bool {
        let mut at = self.at;
        while matches!(self.tokens.get(at).map(|t| &t.tok), Some(Tok::Newline)) {
            at += 1;
        }
        matches!(self.tokens.get(at).map(|t| &t.tok), Some(Tok::Punct("|>")))
    }

    /// Parses operands joined by `or`.
    fn either(&mut self) -> Result<Expr, Error> {
        let left = self.both()?;
        self.either_rest(left)
    }

    /// Parses trailing `or` operands continuing from `left`.
    fn either_rest(&mut self, mut left: Expr) -> Result<Expr, Error> {
        while self.tok() == &Tok::Keyword("or") {
            self.bump();
            self.skip_newlines();
            let right = self.both()?;
            left = logic(Form::Or, left, right);
        }
        Ok(left)
    }

    /// Continues parsing an `either` expression from an already-parsed operand.
    fn either_from(&mut self, operand: Expr) -> Result<Expr, Error> {
        let left = self.product_rest(operand)?;
        let left = self.sum_rest(left)?;
        let left = self.range_rest(left)?;
        let left = self.comparison_rest(left)?;
        let left = self.both_rest(left)?;
        self.either_rest(left)
    }

    /// Parses operands joined by `and`.
    fn both(&mut self) -> Result<Expr, Error> {
        let left = self.negation()?;
        self.both_rest(left)
    }

    /// Parses trailing `and` operands continuing from `left`.
    fn both_rest(&mut self, mut left: Expr) -> Result<Expr, Error> {
        while self.tok() == &Tok::Keyword("and") {
            self.bump();
            self.skip_newlines();
            let right = self.negation()?;
            left = logic(Form::And, left, right);
        }
        Ok(left)
    }

    /// Parses `not` before what it covers, or a comparison.
    fn negation(&mut self) -> Result<Expr, Error> {
        if self.tok() != &Tok::Keyword("not") {
            return self.comparison();
        }
        let pos = self.pos();
        self.bump();
        self.skip_newlines();
        let operand = self.negation()?;
        Ok(negated(pos, operand))
    }

    /// Parses `if`, through the block that ends it.
    fn if_expr(&mut self) -> Result<Match, Error> {
        let pos = self.pos();
        self.bump();
        let trailing_lambda = std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Header);
        let of = self.expr();
        self.trailing_lambda = trailing_lambda;
        let of = of?;
        self.expect_punct("{", "`{` to open the block of the `if`")?;
        let (then, then_end) = self.inner_block(Vec::new())?;
        let has_else = self.tok() == &Tok::Keyword("else");
        let (otherwise, end) = if has_else {
            self.bump();
            if self.tok() == &Tok::Keyword("if") {
                let inner = self.if_expr()?;
                let end = inner.arms[1].end;
                (vec![Stmt::Expr(Expr::Match(Box::new(inner)))], end)
            } else {
                self.expect_punct("{", "`{` to open the block of the `else`")?;
                self.inner_block(Vec::new())?
            }
        } else {
            (Vec::new(), then_end)
        };
        Ok(Match {
            pos,
            of,
            arms: vec![
                arm("true", pos, then, then_end),
                arm("false", pos, otherwise, end),
            ],
            form: Form::If {
                otherwise: has_else,
            },
            checked: None,
        })
    }

    /// Parses the statements of a block after its `{`, where a `{` after a
    /// call opens a lambda again, through the `}` that closes it.
    fn inner_block(&mut self, lead: Vec<Stmt>) -> Result<(Vec<Stmt>, Pos), Error> {
        let trailing_lambda = std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Allow);
        let block = self.block_rest(lead);
        self.trailing_lambda = trailing_lambda;
        block
    }

    /// Parses an operand: text, a name, a call, or any other expression
    /// that is not made by an operator, followed by the fields it reads.
    fn operand(&mut self) -> Result<Expr, Error> {
        let pos = self.pos();
        let mut expr = match self.tok() {
            Tok::Str(text) => {
                let text = text.clone();
                self.bump();
                Expr::Text { text, pos }
            }
            Tok::Interp(pieces) => {
                let pieces = pieces.clone();
                self.bump();
                self.interpolation(&pieces, pos)?
            }
            Tok::Number(text) => {
                let text = text.clone();
                self.number_literal(text, pos)?
            }
            // A `-` directly before a number, where a value may begin, is
            // part of the number.
            Tok::Punct("-") if self.negative_number_follows(pos) => {
                self.negative_number_literal(pos)?
            }
            Tok::Ident(name) => {
                let name = name.clone();
                self.bump();
                self.call_or_name(None, name, pos)?
            }
            Tok::Punct(".") => self.case_expr(pos)?,
            Tok::Keyword("match") => Expr::Match(Box::new(self.match_expr()?)),
            Tok::Keyword("if") => Expr::Match(Box::new(self.if_expr()?)),
            Tok::Keyword("loop") => Expr::Loop(Box::new(self.loop_expr()?)),
            Tok::Keyword("for") => Expr::For(Box::new(self.for_expr()?)),
            Tok::Keyword("try") => {
                self.bump();
                let operand = self.operand()?;
                return Ok(split(pos, operand));
            }
            // `-x` is the number that `0 - x` is, so its range is the negation of
            // the range of `x`.
            Tok::Punct("-") => {
                self.bump();
                let operand = self.operand()?;
                return Ok(Expr::Arith {
                    op: ArithOp::Sub,
                    left: Box::new(Expr::Number {
                        text: "0".to_string(),
                        magnitude: 0,
                        negative: false,
                        pos,
                    }),
                    right: Box::new(operand),
                    op_pos: pos,
                });
            }
            Tok::Punct("(") => self.tuple_expr(pos)?,
            Tok::Punct("{") | Tok::Keyword("fn") => Expr::Lambda(Box::new(self.lambda()?)),
            Tok::Punct("[") => self.list_literal(pos)?,
            tok if starts_expression(tok) => {
                let feature = match tok {
                    Tok::Keyword(word) => {
                        return Err(Error::unsupported(pos, &format!("`{word}`")));
                    }
                    _ => "this expression",
                };
                return Err(Error::unsupported(pos, feature));
            }
            tok => return Err(self.expected("an expression", tok)),
        };
        while matches!(self.tok(), Tok::Punct("." | "["))
            || (self.tok() == &Tok::Punct("(")
                && (matches!(expr, Expr::Call(_) | Expr::Field { .. })
                    || matches!(&expr, Expr::Index { of, .. } if matches!(&**of, Expr::Name { .. }))
                    || matches!(&expr, Expr::Slice { of, from: Some(_), to: Some(_), .. } if matches!(&**of, Expr::Name { .. }))))
            || (self.trailing_lambda_follows()
                && (matches!(expr, Expr::Field { .. })
                    || matches!(&expr, Expr::Index { of, .. } if matches!(&**of, Expr::Name { .. }))
                    || matches!(&expr, Expr::Slice { of, from: Some(_), to: Some(_), .. } if matches!(&**of, Expr::Name { .. }))))
        {
            if self.tok() == &Tok::Punct("(") || self.trailing_lambda_follows() {
                let has_parens = self.tok() == &Tok::Punct("(");
                if let Expr::Index {
                    of,
                    index,
                    pos: bracket,
                } = expr
                {
                    let Expr::Name { name, pos: at } = *of else {
                        unreachable!("checked")
                    };
                    let mut call = if has_parens {
                        self.call_rest(None, name, at)?
                    } else {
                        let lambda = self.lambda_after()?.expect("checked");
                        let end = lambda.value.pos();
                        Call {
                            through: None,
                            qualifier: None,
                            type_args: Vec::new(),
                            callee: name,
                            pos: at,
                            name_pos: at,
                            args: vec![lambda],
                            end,
                        }
                    };
                    call.type_args = match *index {
                        Expr::Tuple { items, pos } if pos == bracket => items,
                        one => vec![one],
                    };
                    expr = Expr::Call(call);
                    continue;
                }
                if let Expr::Slice {
                    of,
                    from: Some(from),
                    to: Some(to),
                    pos: bracket,
                } = expr
                {
                    let Expr::Name { name, pos: at } = *of else {
                        unreachable!("checked")
                    };
                    let mut call = if has_parens {
                        self.call_rest(None, name, at)?
                    } else {
                        let lambda = self.lambda_after()?.expect("checked");
                        let end = lambda.value.pos();
                        Call {
                            through: None,
                            qualifier: None,
                            type_args: Vec::new(),
                            callee: name,
                            pos: at,
                            name_pos: at,
                            args: vec![lambda],
                            end,
                        }
                    };
                    call.type_args = vec![lists_and_text::range_expr(*from, *to, bracket)];
                    expr = Expr::Call(call);
                    continue;
                }
                let at = expr.pos();
                // A field is called by its name, and a call by what it gives.
                let (name, name_pos) = match &expr {
                    Expr::Field { name, pos, .. } => (name.clone(), *pos),
                    _ => (String::new(), at),
                };
                let mut call = if has_parens {
                    self.call_rest(None, name, name_pos)?
                } else {
                    let lambda = self.lambda_after()?.expect("checked");
                    let end = lambda.value.pos();
                    Call {
                        through: None,
                        qualifier: None,
                        type_args: Vec::new(),
                        callee: name,
                        pos: at,
                        name_pos,
                        args: vec![lambda],
                        end,
                    }
                };
                call.pos = at;
                call.through = Some(Box::new(expr));
                expr = Expr::Call(call);
                continue;
            }
            if self.tok() == &Tok::Punct("[") {
                expr = self.index(expr)?;
                continue;
            }
            self.bump();
            let (name, pos) = self.case_name("a field's name")?;
            expr = match expr {
                Expr::Name {
                    name: qualifier,
                    pos: at,
                } if self.modules.iter().any(|(q, _)| *q == qualifier) => {
                    let module = (self.modules.iter())
                        .find(|(q, _)| *q == qualifier)
                        .map(|(_, m)| m.clone())
                        .unwrap_or_default();
                    self.qualified.push(Qualified {
                        module: module.clone(),
                        written: (qualifier, at),
                        name: (name.clone(), pos),
                    });
                    let mut expr = self.call_or_name(None, format!("{name}@{module}"), pos)?;
                    match &mut expr {
                        Expr::Call(call) => call.pos = at,
                        Expr::Name { pos, .. } => *pos = at,
                        _ => {}
                    }
                    expr
                }
                Expr::Name {
                    name: qualifier,
                    pos: at,
                } => self.call_or_name(Some((qualifier, at)), name, pos)?,
                // `Trait[Type].function(...)` or `Trait[Type].function { ... }`:
                // the types written name the types the trait's function is for.
                Expr::Index {
                    of,
                    index,
                    pos: bracket,
                } if matches!(&*of, Expr::Name { .. })
                    && (self.tok() == &Tok::Punct("(") || self.trailing_lambda_follows()) =>
                {
                    let Expr::Name {
                        name: qualifier,
                        pos: at,
                    } = *of
                    else {
                        unreachable!("checked")
                    };
                    let mut call = if self.tok() == &Tok::Punct("(") {
                        self.call_rest(Some((qualifier, at)), name, pos)?
                    } else {
                        let lambda = self.lambda_after()?.expect("checked");
                        let end = lambda.value.pos();
                        Call {
                            through: None,
                            qualifier: Some((qualifier, at)),
                            type_args: Vec::new(),
                            callee: name,
                            pos: at,
                            name_pos: pos,
                            args: vec![lambda],
                            end,
                        }
                    };
                    // Types separated by commas are a tuple that starts at the
                    // bracket, and a tuple type in parentheses, which starts at
                    // its own parenthesis, is one type.
                    call.type_args = match *index {
                        Expr::Tuple { items, pos } if pos == bracket => items,
                        one => vec![one],
                    };
                    Expr::Call(call)
                }
                Expr::Slice {
                    of,
                    from: Some(from),
                    to: Some(to),
                    pos: bracket,
                } if matches!(&*of, Expr::Name { .. })
                    && (self.tok() == &Tok::Punct("(") || self.trailing_lambda_follows()) =>
                {
                    let Expr::Name {
                        name: qualifier,
                        pos: at,
                    } = *of
                    else {
                        unreachable!("checked")
                    };
                    let mut call = if self.tok() == &Tok::Punct("(") {
                        self.call_rest(Some((qualifier, at)), name, pos)?
                    } else {
                        let lambda = self.lambda_after()?.expect("checked");
                        let end = lambda.value.pos();
                        Call {
                            through: None,
                            qualifier: Some((qualifier, at)),
                            type_args: Vec::new(),
                            callee: name,
                            pos: at,
                            name_pos: pos,
                            args: vec![lambda],
                            end,
                        }
                    };
                    call.type_args = vec![lists_and_text::range_expr(*from, *to, bracket)];
                    Expr::Call(call)
                }
                of => Expr::Field {
                    of: Box::new(of),
                    name,
                    pos,
                },
            };
        }
        if self.tok() == &Tok::Punct("^") {
            return self.arith(ArithOp::Pow, expr, Self::operand);
        }
        Ok(expr)
    }

    /// Records a type written with an imported module before it, as `b.T`,
    /// returning `T@a.b`, or `b.T` when `b` is not an imported module.
    fn qualify_type(
        &mut self,
        qualifier: String,
        pos: Pos,
        member: String,
        member_pos: Pos,
    ) -> String {
        match self.modules.iter().find(|(q, _)| *q == qualifier) {
            Some((_, module)) => {
                let module = module.clone();
                self.qualified.push(Qualified {
                    module: module.clone(),
                    written: (qualifier, pos),
                    name: (member.clone(), member_pos),
                });
                format!("{member}@{module}")
            }
            None => format!("{qualifier}.{member}"),
        }
    }

    /// Parses the statements of a block, after its `{`, through the `}` that
    /// closes it, and gives where that is.
    fn block_rest(&mut self, lead: Vec<Stmt>) -> Result<(Vec<Stmt>, Pos), Error> {
        let mut block = Block {
            inner: lead,
            ..Block::default()
        };
        loop {
            self.skip_newlines();
            if self.tok() == &Tok::Punct("}") {
                let end = self.pos();
                self.bump();
                return Ok((block.finish(end), end));
            }
            let start = self.at;
            match self.statement_into(&mut block) {
                Ok(()) => {}
                Err(e) if e.unbuilt => {
                    if !self.read_past_statement(start, e.clone(), &mut block) {
                        return Err(e);
                    }
                }
                Err(e) => return Err(e),
            }
        }
    }

    /// Reads past a statement that uses what is not built yet, from the
    /// token `start`, so that the statements after it are checked. In its
    /// place the block holds a binding of the name it defines, if it defines
    /// one, to what is not built, so that uses of the name are not said to
    /// have none. Gives whether the end of the statement was found.
    fn read_past_statement(&mut self, start: usize, error: Error, block: &mut Block) -> bool {
        let pos = error.pos;
        self.unbuilt.push(error);
        let found = self.skip_statement(start);
        let var = self.tokens[start].tok == Tok::Keyword("mut");
        let first = start + usize::from(var);
        // The names the statement binds: one, or those of a tuple taken
        // apart, which are the names in its parentheses.
        let names: Vec<(&String, Pos)> = match &self.tokens[first].tok {
            Tok::Ident(n)
                if matches!(
                    self.tokens.get(first + 1).map(|t| &t.tok),
                    Some(Tok::Punct("=" | ":"))
                ) =>
            {
                vec![(n, self.tokens[first].pos)]
            }
            Tok::Punct("(") => {
                let close = self.tokens[first..]
                    .iter()
                    .position(|t| t.tok == Tok::Punct(")"))
                    .map_or(first, |i| first + i);
                if self.tokens.get(close + 1).map(|t| &t.tok) == Some(&Tok::Punct("=")) {
                    (self.tokens[first..close].iter())
                        .filter_map(|t| match &t.tok {
                            Tok::Ident(n) => Some((n, t.pos)),
                            _ => None,
                        })
                        .collect()
                } else {
                    Vec::new()
                }
            }
            _ => Vec::new(),
        };
        if names.is_empty() {
            block.inner.push(Stmt::Expr(Expr::Unbuilt { pos }));
        }
        for (name, at) in names {
            block.inner.push(Stmt::Define {
                name: name.clone(),
                pos: at,
                ty: None,
                var,
                value: Expr::Unbuilt { pos },
            });
        }
        found
    }
}

/// The items shared, as a `File` holds them.
fn share<T>(items: Vec<T>) -> Vec<Arc<T>> {
    items.into_iter().map(Arc::new).collect()
}

/// Whether the token is a float written out, or the name of a float type.
fn writes_float(token: &Token) -> bool {
    match &token.tok {
        Tok::Number(text) => {
            let (num, _) = crate::lexer::split_number_suffix(text);
            !num.starts_with(['\'', '0']) && num.contains(['.', 'e', 'E'])
                || num.starts_with("0.")
                || num.starts_with("0e")
                || num.starts_with("0E")
        }
        Tok::Ident(name) => name == "f32" || name == "f64",
        // The expressions in a string are tokens too.
        Tok::Interp(pieces) => pieces.iter().any(|piece| match piece {
            Piece::Expr(tokens) => tokens.iter().any(writes_float),
            Piece::Text(_) => false,
        }),
        _ => false,
    }
}

/// What the size of an array type is from `at` on: products joined by `+` and
/// `-`, worked out exactly. It is `Err(None)` where the tokens are not such a
/// size, and an error where a number in it is not written in decimal digits or
/// what is worked out is too great to hold.
fn size_sum(parts: &[&Tok], at: &mut usize) -> Result<i128, Option<String>> {
    let mut value = size_product(parts, at)?;
    while let Some(Tok::Punct(op @ ("+" | "-"))) = parts.get(*at) {
        *at += 1;
        let next = size_product(parts, at)?;
        value = match *op {
            "+" => value.checked_add(next),
            _ => value.checked_sub(next),
        }
        .ok_or_else(too_great)?;
    }
    Ok(value)
}

fn size_product(parts: &[&Tok], at: &mut usize) -> Result<i128, Option<String>> {
    let mut value = size_atom(parts, at)?;
    while let Some(Tok::Punct(op @ ("*" | "/" | "%"))) = parts.get(*at) {
        *at += 1;
        let next = size_atom(parts, at)?;
        value = match *op {
            "*" => value.checked_mul(next).ok_or_else(too_great)?,
            "/" => {
                if next == 0 {
                    return Err(Some(format!(
                        "division by zero in the size `{}`",
                        written_size(parts)
                    )));
                }
                value.checked_div(next).ok_or_else(too_great)?
            }
            _ => {
                if next == 0 {
                    return Err(Some(format!(
                        "remainder by zero in the size `{}`",
                        written_size(parts)
                    )));
                }
                value.checked_rem(next).ok_or_else(too_great)?
            }
        };
    }
    Ok(value)
}

fn size_atom(parts: &[&Tok], at: &mut usize) -> Result<i128, Option<String>> {
    match parts.get(*at) {
        Some(Tok::Punct("-")) => {
            *at += 1;
            let value = size_atom(parts, at)?;
            value.checked_neg().ok_or_else(too_great)
        }
        Some(Tok::Number(text)) => {
            *at += 1;
            let digits = text.replace('_', "");
            if !digits.bytes().all(|b| b.is_ascii_digit()) {
                return Err(Some(
                    "the size of an array is a whole number written in decimal digits".to_string(),
                ));
            }
            digits.parse::<i128>().map_err(|_| too_great())
        }
        Some(Tok::Punct("(")) => {
            *at += 1;
            let value = size_sum(parts, at)?;
            if parts.get(*at) != Some(&&Tok::Punct(")")) {
                return Err(None);
            }
            *at += 1;
            Ok(value)
        }
        _ => Err(None),
    }
}

fn too_great() -> Option<String> {
    Some("the size of an array needs more than 64 bits, which is not built yet".to_string())
}

/// How the size of an array type is written.
fn written_size(parts: &[&Tok]) -> String {
    let mut out = String::new();
    for t in parts {
        match t {
            Tok::Number(text) => out.push_str(text),
            Tok::Punct(p @ ("(" | ")")) => out.push_str(p),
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
