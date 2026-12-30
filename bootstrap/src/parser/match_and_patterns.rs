//! Parses `match` expressions, `match check(...)`, patterns, and destructuring
//! bindings.

use super::*;

/// Whether a token starts a pattern that is not a name: a tuple, a case, a
/// literal, or a list.
pub(super) fn starts_pattern(tok: &Tok) -> bool {
    matches!(
        tok,
        Tok::Punct("(" | "." | "[" | "-") | Tok::Number(_) | Tok::Str(_) | Tok::Interp(_)
    )
}

/// The name that stands for a value a pattern takes apart, and where the
/// pattern is. No source text can write it, so a call cannot give it by name.
pub(super) fn hidden(pattern: &Pattern) -> (String, Pos) {
    let pos = pattern.pos();
    (format!("pattern@{}:{}", pos.line, pos.col), pos)
}

/// The binding of a pattern to the name that stands for what it takes apart.
pub(super) fn taken_apart(pattern: Pattern, name: &str, pos: Pos) -> Stmt {
    Stmt::Destructure {
        pattern,
        ty: None,
        value: Expr::Name {
            name: name.to_string(),
            pos,
        },
    }
}

/// `match check(c) { .some(p) { a } .none { b } }`, which tests `c` once and
/// runs `a` where it holds and `b` where it does not, as `if c { a } else { b }`
/// does. The proof `p` is used by nothing but `arith`, so it is not kept.
fn checked_match(pos: Pos, call: &Call, arms: Vec<Arm>) -> Result<Match, Error> {
    let shape = |fix: &str| {
        Error::new(
            call.name_pos,
            "`check` is matched with the two arms `.some(p)` and `.none`",
        )
        .with_fix(fix.to_string())
    };
    let [test] = call.args.as_slice() else {
        return Err(
            Error::new(call.name_pos, "`check` takes the one statement to test")
                .with_fix("write `check(a < b)`".to_string()),
        );
    };
    if test.name.is_some() || test.after {
        return Err(shape(
            "write the statement as the one argument, with no name",
        ));
    }
    // Whether the arm is the case `want`, and what it holds: nothing, or a
    // name that is not a `mut`.
    let holds = |arm: &Arm, want: &str| match &arm.pattern {
        Pattern::Case { name, inner, .. } if name == want => match inner.as_deref() {
            None => Some(false),
            Some(Pattern::Bind { var: None, .. }) => Some(true),
            Some(_) => None,
        },
        _ => None,
    };
    let [first, second] = arms.as_slice() else {
        return Err(shape("write `.some(p) { ... }` and `.none { ... }`"));
    };
    let (some, none) = if holds(first, "some") == Some(true) && holds(second, "none") == Some(false)
    {
        (first, second)
    } else if holds(first, "none") == Some(false) && holds(second, "some") == Some(true) {
        (second, first)
    } else {
        return Err(shape("write `.some(p) { ... }` and `.none { ... }`"));
    };
    let Some(Pattern::Case {
        inner: Some(inner), ..
    }) = Some(&some.pattern)
    else {
        unreachable!("`.some` holds a name")
    };
    let Pattern::Bind { name, pos: at, .. } = &**inner else {
        unreachable!("`.some` holds a name")
    };
    let proof = (name.clone(), *at);
    Ok(Match {
        pos,
        of: test.value.clone(),
        arms: vec![
            Arm {
                pattern: bool_case("true", some.pattern.pos()),
                ..some.clone()
            },
            Arm {
                pattern: bool_case("false", none.pattern.pos()),
                ..none.clone()
            },
        ],
        form: Form::If { otherwise: true },
        checked: Some(proof),
    })
}

/// The pattern of the case of `bool` named `name`.
fn bool_case(name: &str, pos: Pos) -> Pattern {
    Pattern::Case {
        qualifier: None,
        name: name.to_string(),
        pos,
        inner: None,
    }
}

impl Parser<'_> {
    /// Parses the rest of a statement that takes a value apart, from the
    /// `:` or `=` after its pattern.
    pub(super) fn destructure(&mut self, pattern: Pattern) -> Result<Stmt, Error> {
        let mut ty = None;
        if self.tok() == &Tok::Punct(":") {
            self.bump();
            ty = Some(self.ty()?);
        }
        self.assignment_not_built()?;
        self.expect_punct("=", "`=`")?;
        let value = self.expr()?;
        Ok(Stmt::Destructure { pattern, ty, value })
    }

    /// Parses a `match`, through the `}` that closes it.
    pub(super) fn match_expr(&mut self) -> Result<Match, Error> {
        let pos = self.pos();
        self.bump();
        let trailing_lambda = std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Header);
        let of = self.expr();
        self.trailing_lambda = trailing_lambda;
        let of = of?;
        self.expect_punct("{", "`{` to open the blocks of the `match`")?;
        let mut arms = Vec::new();
        loop {
            self.skip_newlines();
            if self.tok() == &Tok::Punct("}") {
                break;
            }
            let pattern = self.pattern()?;
            self.expect_punct("{", "`{` to open the pattern's block")?;
            let (body, end) = self.inner_block(Vec::new())?;
            match self.tok() {
                Tok::Newline | Tok::Punct("}") => {}
                tok => return Err(self.expected("a line break or `}`", tok)),
            }
            arms.push(Arm { pattern, body, end });
        }
        self.bump();
        if let Expr::Call(call) = &of
            && call.callee == "check"
            && call.qualifier.is_none()
            && call.through.is_none()
        {
            return checked_match(pos, call, arms);
        }
        Ok(Match {
            pos,
            of,
            arms,
            form: Form::Match,
            checked: None,
        })
    }

    /// Parses the optional `(pattern)` after a case name in a pattern.
    fn case_pattern_inner(&mut self) -> Result<Option<Box<Pattern>>, Error> {
        let mut inner = None;
        if self.tok() == &Tok::Punct("(") {
            self.bump();
            // `.a(())` is `.a`, as a case that holds `()` holds
            // nothing.
            if self.tok() == &Tok::Punct("(") && self.next_tok() == &Tok::Punct(")") {
                self.bump();
                self.bump();
            } else {
                inner = Some(Box::new(self.pattern()?));
            }
            self.expect_punct(")", "`)`")?;
        }
        Ok(inner)
    }

    /// Parses a pattern.
    pub(super) fn pattern(&mut self) -> Result<Pattern, Error> {
        let pos = self.pos();
        match self.tok() {
            // `true` and `false` are the cases of `bool` in a pattern too.
            Tok::Ident(name) if name == "true" || name == "false" => {
                let name = name.clone();
                self.bump();
                Ok(Pattern::Case {
                    qualifier: None,
                    name,
                    pos,
                    inner: None,
                })
            }
            Tok::Ident(name) => {
                let name = name.clone();
                self.bump();
                if name == "code" && self.tok() == &Tok::Punct("{") {
                    let saved = self.at;
                    let saved_qualified = self.qualified.len();
                    let saved_unbuilt = self.unbuilt.len();
                    self.bump();
                    if let Ok((body, _)) = self.inner_block(Vec::new())
                        && matches!(self.tok(), Tok::Punct("{" | ")" | "," | "]"))
                    {
                        return Ok(Pattern::Code { pos, body });
                    }
                    self.at = saved;
                    self.qualified.truncate(saved_qualified);
                    self.unbuilt.truncate(saved_unbuilt);
                }
                if self.tok() == &Tok::Punct(".") {
                    let dot = self.pos();
                    self.bump();
                    let (second, second_pos) = self.case_name("a case's name")?;
                    if self.tok() == &Tok::Punct(".") {
                        let dot2 = self.pos();
                        self.bump();
                        let (case, _) = self.case_name("a case's name")?;
                        let enum_name = self.qualify_type(name, pos, second, second_pos);
                        let inner = self.case_pattern_inner()?;
                        return Ok(Pattern::Case {
                            qualifier: Some(Box::new((enum_name, pos))),
                            name: case,
                            pos: dot2,
                            inner,
                        });
                    }
                    let inner = self.case_pattern_inner()?;
                    return Ok(Pattern::Case {
                        qualifier: Some(Box::new((name, pos))),
                        name: second,
                        pos: dot,
                        inner,
                    });
                }
                Ok(Pattern::Bind {
                    name,
                    pos,
                    var: None,
                })
            }
            Tok::Keyword("mut") => {
                self.bump();
                let (name, at) = self.defined("the name of the `mut`")?;
                Ok(Pattern::Bind {
                    name,
                    pos: at,
                    var: Some(pos),
                })
            }
            Tok::Punct(".") => {
                self.bump();
                let (name, _) = self.case_name("a case's name")?;
                let inner = self.case_pattern_inner()?;
                Ok(Pattern::Case {
                    qualifier: None,
                    name,
                    pos,
                    inner,
                })
            }
            Tok::Punct("(") => {
                let items = self.list(Self::pattern)?;
                match items.len() {
                    0 => Err(Error::new(pos, "expected a pattern, found `()`")),
                    1 => Err(Error::unsupported(pos, "one pattern in parentheses")),
                    _ => Ok(Pattern::Tuple { pos, items }),
                }
            }
            Tok::Punct("[") => {
                let items = self.list_until("]", Self::pattern)?;
                Ok(Pattern::List { pos, items })
            }
            Tok::Number(text) => {
                let text = text.clone();
                self.bump();
                self.number_pattern(text, false, pos)
            }
            Tok::Punct("-")
                if matches!(self.next_tok(), Tok::Number(_))
                    && self.tokens[self.at + 1].pos
                        == (Pos {
                            line: pos.line,
                            col: pos.col + 1,
                        }) =>
            {
                self.bump();
                let Tok::Number(text) = self.tok().clone() else {
                    unreachable!("a number")
                };
                self.bump();
                self.number_pattern(text, true, pos)
            }
            Tok::Str(text) => {
                let text = text.clone();
                self.bump();
                Ok(Pattern::Text { text, pos })
            }
            Tok::Interp(_) => Err(Error::new(pos, "a text in a pattern holds no expression")),
            tok => Err(self.expected("a pattern", tok)),
        }
    }

    /// The pattern for a whole number or a character written as `text`.
    pub(super) fn number_pattern(
        &mut self,
        text: String,
        negative: bool,
        pos: Pos,
    ) -> Result<Pattern, Error> {
        match number(text, negative, pos)? {
            Expr::Number {
                text,
                magnitude,
                negative,
                pos,
            } => Ok(Pattern::Number {
                text,
                magnitude,
                negative,
                pos,
            }),
            _ => Err(Error::new(pos, "a float cannot be a pattern")),
        }
    }
}
