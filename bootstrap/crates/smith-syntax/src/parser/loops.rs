//! Parses `loop` expressions: open-ended loops, `loop decreases`, `loop i in
//! a..b`, `loop v in xs`, and `invariant` clauses.

use super::*;

/// A `loop`: over a range of whole numbers when it has one, and otherwise
/// open-ended, running until a `break`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Loop {
    /// Where `loop` is.
    pub pos: Pos,
    pub range: Option<Range>,
    /// The list a `loop v in xs` runs over.
    pub over: Option<Over>,
    /// The measure of an open-ended `loop decreases e`.
    pub decreases: Option<Expr>,
    /// What a `loop i in a..b` states as true at the start of each pass, one
    /// expression for each `invariant`.
    pub invariants: Vec<Expr>,
    pub body: Vec<Stmt>,
    /// Where the `}` that closes the body is.
    pub end: Pos,
}

/// The head of a `loop` over a range: `i in a..b`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Range {
    /// The name each number is given, and where it is.
    pub name: String,
    pub pos: Pos,
    pub from: Expr,
    pub to: Expr,
}

/// The head of a `loop` over the elements of a value: `v in xs` or `v in take xs`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Over {
    /// The name each element is given, and where it is.
    pub name: String,
    pub pos: Pos,
    /// Where `take` was written after `in`, if it was.
    pub take: Option<Pos>,
    pub value: Expr,
}

impl Parser<'_> {
    /// Parses `loop`, through the block that ends it.
    pub(super) fn loop_expr(&mut self) -> Result<Loop, Error> {
        let pos = self.pos();
        self.bump();
        let mut decreases = None;
        let mut over = None;
        let mut invariants = Vec::new();
        let mut lead = Vec::new();
        let range = match self.tok() {
            Tok::Punct("{") => None,
            Tok::Ident(name) if name == "decreases" => {
                self.bump();
                let trailing_lambda =
                    std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Deny);
                let measure = self.expr();
                self.trailing_lambda = trailing_lambda;
                decreases = Some(measure?);
                None
            }
            tok if starts_pattern(tok)
                || matches!(tok, Tok::Ident(_)) && self.next_tok() == &Tok::Keyword("in") =>
            {
                let at = self.pos();
                let name = if let Tok::Ident(name) = self.tok() {
                    let name = name.clone();
                    self.bump();
                    name
                } else {
                    let pattern = self.binder()?;
                    let (name, _) = hidden(&pattern);
                    lead.push(taken_apart(pattern, &name, at));
                    name
                };
                if self.tok() != &Tok::Keyword("in") {
                    return Err(self.expected("`in`", self.tok()));
                }
                self.bump();
                let take = if self.tok() == &Tok::Keyword("take") {
                    let at = self.pos();
                    self.bump();
                    Some(at)
                } else {
                    None
                };
                let trailing_lambda =
                    std::mem::replace(&mut self.trailing_lambda, TrailingLambda::LoopHeader);
                let head = self.range_head();
                self.trailing_lambda = trailing_lambda;
                let head = head?;
                invariants = self.invariants()?;
                match (take, head) {
                    (Some(at), (_, Some(_))) => {
                        return Err(Error::new(
                            at,
                            "`loop ... in take` is for a list, not a range",
                        ));
                    }
                    (None, (from, Some(to))) => Some(Range {
                        name,
                        pos: at,
                        from,
                        to,
                    }),
                    (take, (value, None)) => {
                        over = Some(Over {
                            name,
                            pos: at,
                            take,
                            value,
                        });
                        None
                    }
                }
            }
            tok => return Err(self.expected("`{`, or a name and `in` and a range", tok)),
        };
        self.expect_punct("{", "`{` to open the body of the `loop`")?;
        let (body, end) = self.inner_block(lead)?;
        Ok(Loop {
            pos,
            range,
            over,
            decreases,
            invariants,
            body,
            end,
        })
    }

    /// Parses the `invariant`s that follow the head of a `loop`, each an
    /// expression, and each of which may start on a line of its own.
    fn invariants(&mut self) -> Result<Vec<Expr>, Error> {
        let mut found = Vec::new();
        loop {
            let before = self.at;
            self.skip_newlines();
            if !matches!(self.tok(), Tok::Ident(name) if name == "invariant") {
                // The `{` that opens the body may follow on a line of its own.
                if found.is_empty() || self.tok() != &Tok::Punct("{") {
                    self.at = before;
                }
                return Ok(found);
            }
            self.bump();
            let trailing_lambda =
                std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Deny);
            let statement = self.expr();
            self.trailing_lambda = trailing_lambda;
            found.push(statement?);
        }
    }

    /// Parses what a `loop` runs over: `a..b`, or a value alone (including an
    /// unparenthesized `|>` pipeline), whose elements it runs over.
    fn range_head(&mut self) -> Result<(Expr, Option<Expr>), Error> {
        let from = if self.tok() == &Tok::Keyword("try") {
            let pos = self.pos();
            self.bump();
            let first = self.operand()?;
            if self.pipe_follows() {
                let piped = self.pipe_rest(first)?;
                let value = self.fallback_rest(split(pos, piped))?;
                return Ok((value, None));
            }
            let prod = self.product_rest(split(pos, first))?;
            self.sum_rest(prod)?
        } else {
            self.sum()?
        };
        if self.tok() != &Tok::Punct("..") {
            let value = self.pipe_rest(from)?;
            let value = self.fallback_rest(value)?;
            return Ok((value, None));
        }
        self.bump();
        self.skip_newlines();
        let to = self.sum()?;
        Ok((from, Some(to)))
    }
}
