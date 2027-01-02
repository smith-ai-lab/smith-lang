//! Parses the feature of effects, `with`, and `try`: the effects in angle brackets in a
//! signature, `with`, which passes the rest of a block to a call, and `try`.

use super::*;

/// An effect: a name, and the operations it lists. Each operation is also one
/// of the file's functions, a function with no body that carries the effect,
/// so it is imported and called as any function is.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EffectDef {
    pub name: String,
    pub pos: Pos,
    /// The names of its operations, in the order written.
    pub operations: Vec<String>,
    /// For each operation, where `pub` is written before it, if it is. An
    /// operation is private to its module unless it is.
    pub public: Vec<Option<Pos>>,
    /// For a group, `effects NAME = <...>`, what it names, as written, and
    /// nothing for a plain effect. A group has no operations.
    pub group: Option<Vec<(String, Pos)>>,
}

/// Whether a function is an operation of an effect, which has no body and
/// ends where it starts.
pub fn is_operation(f: &Function) -> bool {
    f.body.is_empty() && f.end == f.pos
}

/// `try operand`, with `try` at `pos`: what `operand` splits into goes on
/// with the value of `.go`, and leaves the function with that of `.stop`.
pub(super) fn split(pos: Pos, operand: Expr) -> Expr {
    let go = format!("try@{}:{}", pos.line, pos.col);
    let stop = format!("stop@{}:{}", pos.line, pos.col);
    let name = |name: &String| Expr::Name {
        name: name.clone(),
        pos,
    };
    let case = |case: &str, held: &String, body: Expr| Arm {
        pattern: Pattern::Case {
            qualifier: None,
            name: case.to_string(),
            pos,
            inner: Some(Box::new(Pattern::Bind {
                name: held.clone(),
                pos,
                var: None,
            })),
        },
        body: vec![Stmt::Expr(body)],
        end: pos,
    };
    let leave = Expr::Return {
        value: Some(Box::new(name(&stop))),
        pos,
    };
    Expr::Match(Box::new(Match {
        pos,
        of: Expr::Call(Call {
            through: None,
            type_args: Vec::new(),
            qualifier: Some(("Try".to_string(), pos)),
            callee: "split".to_string(),
            pos,
            name_pos: pos,
            args: vec![Arg {
                name: None,
                value: operand,
                after: false,
                mutable: None,
                given_back: false,
                keeps: false,
                take: None,
                written: false,
                piped: None,
                spread: None,
            }],
            end: pos,
        }),
        arms: vec![case("go", &go, name(&go)), case("stop", &stop, leave)],
        form: Form::Try,
        checked: None,
    }))
}

/// `left ?? right`, with `??` at `pos`: what `left` splits into goes on with
/// the value of `.go`, and evaluates `right` lazily when it produces `.stop`.
pub(super) fn fallback(pos: Pos, left: Expr, right: Expr) -> Expr {
    let go = format!("fallback@{}:{}", pos.line, pos.col);
    let go_arm = Arm {
        pattern: Pattern::Case {
            qualifier: None,
            name: "go".to_string(),
            pos,
            inner: Some(Box::new(Pattern::Bind {
                name: go.clone(),
                pos,
                var: None,
            })),
        },
        body: vec![Stmt::Expr(Expr::Name { name: go, pos })],
        end: pos,
    };
    let stop_arm = Arm {
        pattern: Pattern::Case {
            qualifier: None,
            name: "stop".to_string(),
            pos,
            inner: Some(Box::new(Pattern::Bind {
                name: "_".to_string(),
                pos,
                var: None,
            })),
        },
        body: vec![Stmt::Expr(right)],
        end: pos,
    };
    Expr::Match(Box::new(Match {
        pos,
        of: Expr::Call(Call {
            through: None,
            type_args: Vec::new(),
            qualifier: Some(("Try".to_string(), pos)),
            callee: "split".to_string(),
            pos,
            name_pos: pos,
            args: vec![Arg {
                name: None,
                value: left,
                after: false,
                mutable: None,
                given_back: false,
                keeps: false,
                take: None,
                written: false,
                piped: None,
                spread: None,
            }],
            end: pos,
        }),
        arms: vec![go_arm, stop_arm],
        form: Form::Fallback,
        checked: None,
    }))
}

/// A line of a block: one or more statements, or a `with`.
pub(super) enum Line {
    Stmt(Box<Stmt>),
    Stmts(Vec<Stmt>),
    With(Box<Wrapper>),
}

/// What a statement passes the rest of its block to: a call, with a lambda
/// to be written after it that holds the rest of the block. The lambda
/// starts with the statements in `lead`, which bind what it is given.
pub(super) struct Wrapper {
    call: Call,
    pos: Pos,
    params: Vec<Named>,
    lead: Vec<Stmt>,
}

/// The statements of a block as they are read: those in the lambda the last
/// `with` or `try` opened, and, for each such lambda, the statements before
/// it and what it is passed to.
#[derive(Default)]
pub(super) struct Block {
    pub(super) outer: Vec<(Vec<Stmt>, Wrapper)>,
    pub(super) inner: Vec<Stmt>,
}

impl Block {
    /// The rest of the block is passed to the call.
    pub(super) fn wrap(&mut self, mut w: Wrapper) {
        let lead = std::mem::take(&mut w.lead);
        let before = std::mem::replace(&mut self.inner, lead);
        self.outer.push((before, w));
    }

    /// The statements of the block, each lambda closed by the `}` at `end`.
    pub(super) fn finish(mut self, end: Pos) -> Vec<Stmt> {
        while let Some((mut before, w)) = self.outer.pop() {
            let lambda = Expr::Lambda(Box::new(Lambda {
                pos: w.pos,
                generics: Vec::new(),
                types: w.params.iter().map(|_| None).collect(),
                mutable: w.params.iter().map(|_| false).collect(),
                takes: w.params.iter().map(|_| false).collect(),
                params: w.params,
                result: None,
                body: std::mem::take(&mut self.inner),
                end,
            }));
            let mut call = w.call;
            call.args.push(Arg {
                name: None,
                value: lambda,
                after: true,
                mutable: None,
                given_back: false,
                keeps: false,
                take: None,
                written: false,
                piped: None,
                spread: None,
            });
            before.push(Stmt::Expr(Expr::Call(call)));
            self.inner = before;
        }
        self.inner
    }
}

impl Parser<'_> {
    /// Parses the effects in angle brackets after a function's signature, if
    /// it has any. A `<` there opens them, as no comparison can stand after
    /// the parameters or the result.
    pub(super) fn effects(&mut self) -> Result<Effects, Error> {
        let mut effects = Vec::new();
        if self.tok() == &Tok::Punct("<") {
            let open = self.pos();
            self.bump();
            if self.tok() == &Tok::Punct(">") {
                return Err(
                    Error::new(open, "a list of effects names at least one effect")
                        .with_fix("write no effects, and leave out `<>`"),
                );
            }
            loop {
                let (mut name, pos) = self.ident("an effect")?;
                if self.tok() == &Tok::Punct(".") {
                    self.bump();
                    let (member, member_pos) = self.ident("an effect")?;
                    name = self.qualify_type(name, pos, member, member_pos);
                }
                effects.push((name, pos));
                match self.tok() {
                    Tok::Punct(",") => {
                        self.bump();
                        self.skip_newlines();
                        if self.tok() == &Tok::Punct(">") {
                            break;
                        }
                    }
                    Tok::Punct(">") => break,
                    tok => return Err(self.expected("`,` or `>`", tok)),
                }
            }
            self.bump();
        }
        Ok(effects)
    }

    /// Parses an effect and the line break after it: its operations are
    /// returned as functions, each carrying the effect.
    pub(super) fn declare_effect(&mut self) -> Result<(EffectDef, Vec<Function>), Error> {
        self.bump();
        let (name, pos) = self.defined("the effect's name")?;
        self.expect_punct("{", "`{` to open the effect's operations")?;
        let mut operations = Vec::new();
        let mut public = Vec::new();
        loop {
            self.skip_newlines();
            let mut marked = None;
            if self.tok() == &Tok::Keyword("pub") {
                marked = Some(self.pos());
                self.bump();
            }
            match self.tok() {
                Tok::Punct("}") if marked.is_none() => break,
                Tok::Keyword("fn") => {}
                tok => return Err(self.expected("an operation's signature or `}`", tok)),
            }
            public.push(marked);
            let (op, at, generics, params, result, result_name, mut effects) = self.signature()?;
            match self.tok() {
                Tok::Newline | Tok::Punct("}") => {}
                Tok::Keyword("requires" | "ensures") => {
                    return Err(Error::unsupported(self.pos(), "a contract"));
                }
                tok => return Err(self.expected("a line break or `}`", tok)),
            }
            effects.insert(0, (name.clone(), at));
            operations.push(Function {
                name: op,
                pos: at,
                generics,
                params,
                result,
                result_name,
                effects,
                requires: Vec::new(),
                needs: Vec::new(),
                notes: Vec::new(),
                decreases: Vec::new(),
                ensures: Vec::new(),
                body: Vec::new(),
                end: at,
            });
        }
        self.bump();
        match self.tok() {
            Tok::Newline | Tok::Eof => {}
            tok => return Err(self.expected("a line break", tok)),
        }
        let names = operations.iter().map(|f| f.name.clone()).collect();
        Ok((
            EffectDef {
                name,
                pos,
                operations: names,
                public,
                group: None,
            },
            operations,
        ))
    }

    /// Parses `effects NAME = <e1, e2>`, a group, and the line break after it.
    pub(super) fn declare_group(&mut self) -> Result<EffectDef, Error> {
        self.bump();
        let (name, pos) = self.defined("the group's name")?;
        self.expect_punct("=", "`=` after the group's name")?;
        if self.tok() != &Tok::Punct("<") {
            return Err(self.expected("`<` to open the effects the group names", self.tok()));
        }
        let members = self.effects()?;
        match self.tok() {
            Tok::Newline | Tok::Eof => {}
            tok => return Err(self.expected("a line break", tok)),
        }
        Ok(EffectDef {
            name,
            pos,
            operations: Vec::new(),
            public: Vec::new(),
            group: Some(members),
        })
    }

    /// Parses `with e` or `with x = e`, whose call `e` is passed the rest
    /// of the block as a lambda that takes `x`.
    pub(super) fn with(&mut self) -> Result<Wrapper, Error> {
        let pos = self.pos();
        self.bump();
        let mut params = Vec::new();
        let mut lead = Vec::new();
        let binds = match self.tok() {
            Tok::Ident(_) => self.next_tok() == &Tok::Punct("="),
            Tok::Keyword("mut") | Tok::Punct("(") => true,
            _ => false,
        };
        if binds {
            let pattern = self.pattern()?;
            self.expect_punct("=", "`=` after the pattern of `with`")?;
            match pattern {
                Pattern::Bind {
                    name,
                    pos,
                    var: None,
                } => params.push((name, pos)),
                pattern => {
                    let name = format!("with@{}:{}", pos.line, pos.col);
                    let value = Expr::Name {
                        name: name.clone(),
                        pos,
                    };
                    lead.push(match pattern {
                        Pattern::Bind {
                            name: x,
                            pos: at,
                            var: Some(_),
                        } => Stmt::Define {
                            name: x,
                            pos: at,
                            ty: None,
                            var: true,
                            value,
                        },
                        pattern => Stmt::Destructure {
                            pattern,
                            ty: None,
                            value,
                        },
                    });
                    params.push((name, pos));
                }
            }
        }
        match self.expr()? {
            Expr::Call(call) => Ok(Wrapper {
                call,
                pos,
                params,
                lead,
            }),
            other => Err(Error::new(
                other.pos(),
                "`with` passes the rest of the block to a call, and this is not one",
            )),
        }
    }
}
