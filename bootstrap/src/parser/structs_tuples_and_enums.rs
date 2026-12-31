//! Parses struct, type alias, and enum definitions, tuple types and
//! expressions, tuple statements, and enum case expressions.

use super::*;

/// A struct definition.
#[derive(Debug, PartialEq, Eq)]
pub struct Struct {
    pub name: String,
    pub pos: Pos,
    pub generics: Vec<Generic>,
    pub fields: Vec<Field>,
    /// The type it names, when it is a `type` alias and not a struct. An alias
    /// has no fields, and is the type it names.
    pub alias: Option<Type>,
}

/// An enum definition.
#[derive(Debug, PartialEq, Eq)]
pub struct Enum {
    pub name: String,
    pub pos: Pos,
    pub generics: Vec<Generic>,
    pub cases: Vec<CaseDef>,
}

/// A case of an enum, and the type it holds, if it holds one.
#[derive(Debug, PartialEq, Eq)]
pub struct CaseDef {
    pub name: String,
    pub pos: Pos,
    pub ty: Option<Type>,
}

/// A field of a struct, its type, and its default, if it has one.
#[derive(Debug, PartialEq, Eq)]
pub struct Field {
    pub name: String,
    pub pos: Pos,
    pub ty: Type,
    /// The function type the field is written with, when it is one: `ty` is
    /// then the type parameter that stands for the function it holds.
    pub function: Option<Type>,
    pub default: Option<Expr>,
    /// Where `pub` is, when the field is written with it.
    pub public: Option<Pos>,
}

impl Parser<'_> {
    /// Parses a struct and the line break after it.
    pub(super) fn structure(&mut self) -> Result<Struct, Error> {
        self.bump();
        let (name, pos) = self.defined("the struct's name")?;
        let mut generics = self.generics()?;
        self.expect_punct("{", "`{` to open the struct's fields")?;
        let mut fields = Vec::new();
        loop {
            self.skip_newlines();
            let mut public = None;
            match self.tok() {
                Tok::Punct("}") => break,
                Tok::Keyword("pub") => {
                    public = Some(self.pos());
                    self.bump();
                }
                _ => {}
            }
            let (name, pos) = self.defined("a field or `}`")?;
            self.expect_punct(":", "`:` and the field's type")?;
            // A field whose type is a statement holds a proof of it.
            let proof = self.statement_type();
            self.no_names = Some(NoNames::Field);
            let ty = match proof {
                Some(statement) => Ok(statement),
                None => self.ty(),
            };
            self.no_names = None;
            let mut ty = ty?;
            // A field of a function type is a field whose type is a type
            // parameter that no source writes: the struct is a type of its own
            // for each function it holds, as the function a value of a
            // function type is must be known when the program is built.
            let mut function = None;
            if ty.function && !ty.is_proof_fn() {
                function = Some(ty.clone());
                let implicit = format!("{name}@function");
                generics.push(Generic {
                    name: implicit.clone(),
                    pos,
                    out: None,
                    bound: None,
                    default: None,
                });
                ty = Type {
                    name: implicit,
                    pos: ty.pos,
                    args: Vec::new(),
                    function: false,
                    range: None,
                    statement: None,
                    sizes: Vec::new(),
                    param_names: Vec::new(),
                    unit: None,
                };
            }
            let mut default = None;
            if self.tok() == &Tok::Punct("=") {
                self.bump();
                default = Some(self.default()?);
            }
            match self.tok() {
                Tok::Newline | Tok::Punct("}") => {}
                tok => return Err(self.expected("a line break or `}`", tok)),
            }
            fields.push(Field {
                name,
                pos,
                ty,
                function,
                default,
                public,
            });
        }
        self.bump();
        match self.tok() {
            Tok::Newline | Tok::Eof => Ok(Struct {
                name,
                pos,
                generics,
                fields,
                alias: None,
            }),
            tok => Err(self.expected("a line break", tok)),
        }
    }

    /// Parses `type NAME[T] = TYPE` and the line break after it.
    pub(super) fn alias(&mut self) -> Result<Struct, Error> {
        self.bump();
        let (name, pos) = self.defined("the alias's name")?;
        let generics = self.generics()?;
        self.expect_punct("=", "`=` and the type the alias names")?;
        let ty = self.type_or_statement()?;
        match self.tok() {
            Tok::Newline | Tok::Eof => Ok(Struct {
                name,
                pos,
                generics,
                fields: Vec::new(),
                alias: Some(ty),
            }),
            tok => Err(self.expected("a line break", tok)),
        }
    }

    /// Parses an enum and the line break after it.
    pub(super) fn enumeration(&mut self) -> Result<Enum, Error> {
        self.bump();
        let (name, pos) = self.defined("the enum's name")?;
        let generics = self.generics()?;
        self.expect_punct("{", "`{` to open the enum's cases")?;
        let mut cases = Vec::new();
        loop {
            self.skip_newlines();
            if self.tok() == &Tok::Punct("}") {
                break;
            }
            let (name, pos) = if let Tok::Ident(n) = self.tok() {
                truth_named(n, self.pos())?;
                self.case_name("a case or `}`")?
            } else {
                self.case_name("a case or `}`")?
            };
            let mut ty = None;
            if self.tok() == &Tok::Punct(":") {
                self.bump();
                ty = Some(self.type_or_statement()?);
            }
            match self.tok() {
                Tok::Newline | Tok::Punct("}") => {}
                tok => return Err(self.expected("a line break or `}`", tok)),
            }
            cases.push(CaseDef { name, pos, ty });
        }
        self.bump();
        match self.tok() {
            Tok::Newline | Tok::Eof => Ok(Enum {
                name,
                pos,
                generics,
                cases,
            }),
            tok => Err(self.expected("a line break", tok)),
        }
    }

    /// Parses a tuple type in parentheses, refusing a function type written
    /// without `fn` and one type in parentheses.
    pub(super) fn tuple_type(&mut self, pos: Pos) -> Result<Type, Error> {
        let mut args = self.list(Self::type_or_statement)?;
        if self.tok() == &Tok::Punct("->") {
            let tuple = Type {
                name: String::new(),
                pos,
                args,
                function: false,
                range: None,
                statement: None,
                sizes: Vec::new(),
                param_names: Vec::new(),
                unit: None,
            };
            self.bump();
            let result = self.type_or_statement()?;
            let params = tuple.args.iter().map(Type::written).collect::<Vec<_>>();
            let fix = format!("fn({}) -> {}", params.join(", "), result.written());
            return Err(Error::new(
                pos,
                "a list of types in parentheses is a tuple, and a function type is written with `fn`",
            )
            .with_fix(&fix));
        }
        if args.len() == 1 {
            self.unbuilt
                .push(Error::unsupported(pos, "one type in parentheses"));
            return Ok(args.remove(0));
        }
        Ok(Type {
            name: String::new(),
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

    /// Parses a statement that starts like a tuple: one that takes a value
    /// apart, when a pattern is followed by `:` or `=`, and otherwise an
    /// expression.
    pub(super) fn tuple_statement(&mut self) -> Result<Stmt, Error> {
        let start = self.at;
        let qualified = self.qualified.len();
        let mistake = match self.pattern() {
            Ok(pattern) if matches!(self.tok(), Tok::Punct(":" | "=")) => {
                return self.destructure(pattern);
            }
            Ok(_) => None,
            Err(e) => Some(e),
        };
        self.at = start;
        self.qualified.truncate(qualified);
        // When neither reads it, the mistake to report is the one the
        // reading that got further found.
        let expr = match (self.expr(), &mistake) {
            (Ok(expr), _) => expr,
            (Err(e), Some(m)) if m.pos > e.pos => return Err(mistake.expect("a mistake")),
            (Err(e), _) => return Err(e),
        };
        // A value followed by `=` is meant as a pattern, so the mistake that
        // keeps it from being one is the one to report.
        if let Some(e) = mistake
            && self.tok() == &Tok::Punct("=")
        {
            return Err(e);
        }
        Ok(Stmt::Expr(expr))
    }

    /// Parses an enum case expression `.name` or `.name(payload)`.
    pub(super) fn case_expr(&mut self, pos: Pos) -> Result<Expr, Error> {
        self.bump();
        let (name, _) = self.case_name("a case's name")?;
        let mut payload = None;
        if self.tok() == &Tok::Punct("(") {
            // A case takes no lambda after it.
            let trailing_lambda =
                std::mem::replace(&mut self.trailing_lambda, TrailingLambda::Deny);
            let call = self.call_rest(None, name.clone(), pos);
            self.trailing_lambda = trailing_lambda;
            let call = call?;
            let mut args = call.args.into_iter();
            payload = args.next().map(|arg| match arg.name {
                Some((_, at)) => Err(Error::new(
                    at,
                    "the value a case holds is given by position",
                )),
                None => Ok(Box::new(arg.value)),
            });
            if let Some(extra) = args.next() {
                return Err(Error::new(
                    extra.value.pos(),
                    "a case holds one value, and this is one more",
                ));
            }
        }
        Ok(Expr::Case {
            name,
            pos,
            payload: payload.transpose()?,
        })
    }

    /// Parses a parenthesized expression or a tuple expression.
    pub(super) fn tuple_expr(&mut self, pos: Pos) -> Result<Expr, Error> {
        let mut items = self.list(Self::expr)?;
        if items.len() == 1 {
            Ok(items.pop().expect("one"))
        } else {
            Ok(Expr::Tuple { pos, items })
        }
    }
}
