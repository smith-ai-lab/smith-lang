//! Parses unit-of-measure declarations (`unit m`, `unit Hz = 1 / s`,
//! `unit s = 1000 ms`, `unit ms = 0.001 s`) and dimensional unit annotations
//! on numeric types (`f32<m>`, `f64<m / s>`, `0..60<s>`).

use super::*;

/// A unit-of-measure declaration at the top level of a file.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct UnitDef {
    pub name: String,
    pub pos: Pos,
    /// `None` for a base unit (`unit m`), or `Some` for a derived or scaled
    /// unit (`unit Hz = 1 / s`, `unit s = 1000 ms`, `unit ms = 0.001 s`).
    pub expr: Option<UnitExpr>,
}

/// A dimensional unit expression, used in unit declarations and in unit
/// annotations on numeric types.
#[derive(Clone, Debug, PartialEq, Eq, Hash)]
pub enum UnitExpr {
    /// Dimensionless `1`.
    One(Pos),
    /// A unit name (possibly module-qualified as `name@module`).
    Name(String, Pos),
    /// An exact positive rational scale factor applied to a unit expression:
    /// `(num / den) * inner`. Allowed only in `unit` declarations.
    Scale {
        num: u128,
        den: u128,
        inner: Box<UnitExpr>,
        pos: Pos,
    },
    /// Product `left * right`.
    Mul(Box<UnitExpr>, Box<UnitExpr>, Pos),
    /// Quotient `left / right`.
    Div(Box<UnitExpr>, Box<UnitExpr>, Pos),
    /// Integer power `base ^ exp`.
    Pow(Box<UnitExpr>, i32, Pos),
}

impl UnitExpr {
    pub fn pos(&self) -> Pos {
        match self {
            UnitExpr::One(p)
            | UnitExpr::Name(_, p)
            | UnitExpr::Scale { pos: p, .. }
            | UnitExpr::Mul(_, _, p)
            | UnitExpr::Div(_, _, p)
            | UnitExpr::Pow(_, _, p) => *p,
        }
    }

    /// How the unit expression is written in source.
    pub fn written(&self) -> String {
        match self {
            UnitExpr::One(_) => "1".to_string(),
            UnitExpr::Name(n, _) => n.split('@').next().unwrap_or(n).to_string(),
            UnitExpr::Scale {
                num, den, inner, ..
            } => {
                if *den == 1 {
                    format!("{num} {}", inner.written())
                } else {
                    format!("{num} / {den} {}", inner.written())
                }
            }
            UnitExpr::Mul(a, b, _) => format!("{} * {}", a.written(), b.written()),
            UnitExpr::Div(a, b, _) => format!("{} / {}", a.written(), b.written()),
            UnitExpr::Pow(base, exp, _) => match base.as_ref() {
                UnitExpr::Mul(..) | UnitExpr::Div(..) => format!("({})^{exp}", base.written()),
                _ => format!("{}^{exp}", base.written()),
            },
        }
    }
}

/// Greatest common divisor for reducing exact rational scale factors.
pub(crate) fn gcd_u128(mut a: u128, mut b: u128) -> u128 {
    while b != 0 {
        let r = a % b;
        a = b;
        b = r;
    }
    a
}

/// Parses a positive decimal integer or decimal float literal (no exponent,
/// no unit suffix) into a reduced exact rational `(num, den)`.
fn parse_positive_rational(text: &str) -> Option<(u128, u128)> {
    if text.starts_with("0x") || text.starts_with("0b") || text.starts_with('\'') {
        return None;
    }
    let (num_part, suffix) = crate::lexer::split_number_suffix(text);
    if suffix.is_some() || num_part.contains(['e', 'E']) {
        return None;
    }
    if let Some((whole, frac)) = num_part.split_once('.') {
        let mut num = 0u128;
        let mut den = 1u128;
        for c in whole.chars().filter(|&c| c != '_') {
            let d = c.to_digit(10)? as u128;
            num = num.checked_mul(10)?.checked_add(d)?;
        }
        for c in frac.chars().filter(|&c| c != '_') {
            let d = c.to_digit(10)? as u128;
            num = num.checked_mul(10)?.checked_add(d)?;
            den = den.checked_mul(10)?;
        }
        if num == 0 {
            return None;
        }
        let g = gcd_u128(num, den);
        Some((num / g, den / g))
    } else {
        let mut num = 0u128;
        for c in num_part.chars().filter(|&c| c != '_') {
            let d = c.to_digit(10)? as u128;
            num = num.checked_mul(10)?.checked_add(d)?;
        }
        if num == 0 {
            return None;
        }
        Some((num, 1))
    }
}

/// Parses a non-negative decimal integer (no suffix) into `u128`.
fn parse_plain_u128(text: &str) -> Option<u128> {
    if text.starts_with("0x")
        || text.starts_with("0b")
        || text.starts_with('\'')
        || text.contains(['.', 'e', 'E'])
    {
        return None;
    }
    let (num_part, suffix) = crate::lexer::split_number_suffix(text);
    if suffix.is_some() {
        return None;
    }
    let mut val = 0u128;
    for c in num_part.chars().filter(|&c| c != '_') {
        let d = c.to_digit(10)? as u128;
        val = val.checked_mul(10)?.checked_add(d)?;
    }
    Some(val)
}

impl Parser<'_> {
    /// Parses a top-level unit declaration:
    /// `unit m`
    /// `unit Hz = 1 / s`
    /// `unit N = kg * m / s^2`
    /// `unit s = 1000 ms`
    /// `unit ms = 1 / 1000 s`
    /// `unit ms = 0.001 s`
    pub(super) fn unit_def(&mut self) -> Result<UnitDef, Error> {
        self.bump(); // `unit`
        let (name, pos) = self.defined("the unit's name")?;
        let expr = if self.tok() == &Tok::Punct("=") {
            self.bump();
            Some(self.unit_decl_expr()?)
        } else {
            None
        };
        Ok(UnitDef { name, pos, expr })
    }

    /// Parses the right-hand side of a `unit NAME = ...` declaration, allowing
    /// an optional leading exact rational scale factor.
    fn unit_decl_expr(&mut self) -> Result<UnitExpr, Error> {
        let pos = self.pos();
        if let Tok::Number(text) = self.tok().clone() {
            // `1` followed by newline/EOF is dimensionless `1`.
            // `1 / <ident-or-(>` is `1 / s`, a derived unit with scale 1/1.
            // `1 / <number> [*] <unit_expr>` is a scaled unit with scale `1 / den`.
            // `<number> [/ <number>] [*] <unit_expr>` is a scaled unit.
            let is_one = parse_plain_u128(&text) == Some(1);
            if is_one && matches!(self.next_tok(), Tok::Newline | Tok::Eof) {
                self.bump();
                return Ok(UnitExpr::One(pos));
            }
            if is_one
                && self.next_tok() == &Tok::Punct("/")
                && !matches!(self.peek(2), Tok::Number(_))
            {
                return self.unit_expr();
            }
            let Some((mut num, mut den)) = parse_positive_rational(&text) else {
                return Err(Error::new(
                    pos,
                    format!("`{text}` is not a valid positive scale factor for a unit"),
                ));
            };
            self.bump();
            if self.tok() == &Tok::Punct("/") && matches!(self.next_tok(), Tok::Number(_)) {
                self.bump(); // `/`
                let den_pos = self.pos();
                let Tok::Number(den_text) = self.tok().clone() else {
                    unreachable!()
                };
                self.bump();
                let Some((d_num, d_den)) = parse_positive_rational(&den_text) else {
                    return Err(Error::new(
                        den_pos,
                        format!("`{den_text}` is not a valid positive divisor for a unit scale"),
                    ));
                };
                num = num
                    .checked_mul(d_den)
                    .ok_or_else(|| Error::new(pos, "unit scale factor overflows"))?;
                den = den
                    .checked_mul(d_num)
                    .ok_or_else(|| Error::new(pos, "unit scale factor overflows"))?;
                let g = gcd_u128(num, den);
                num /= g;
                den /= g;
            }
            if self.tok() == &Tok::Punct("*") {
                self.bump();
            }
            let inner = self.unit_expr()?;
            if num == 1 && den == 1 {
                return Ok(inner);
            }
            return Ok(UnitExpr::Scale {
                num,
                den,
                inner: Box::new(inner),
                pos,
            });
        }
        self.unit_expr()
    }

    /// Parses a dimensional unit expression: `unit_term { ( "*" | "/" ) unit_term }`.
    pub(super) fn unit_expr(&mut self) -> Result<UnitExpr, Error> {
        let mut left = self.unit_term()?;
        while let Tok::Punct(op @ ("*" | "/")) = self.tok() {
            let op = *op;
            let op_pos = self.pos();
            self.bump();
            let right = self.unit_term()?;
            left = if op == "*" {
                UnitExpr::Mul(Box::new(left), Box::new(right), op_pos)
            } else {
                UnitExpr::Div(Box::new(left), Box::new(right), op_pos)
            };
        }
        Ok(left)
    }

    /// Parses a unit term with an optional integer exponent: `unit_atom [ "^" [ "-" ] INT ]`.
    fn unit_term(&mut self) -> Result<UnitExpr, Error> {
        let base = self.unit_atom()?;
        if self.tok() != &Tok::Punct("^") {
            return Ok(base);
        }
        let op_pos = self.pos();
        self.bump();
        let negative = if self.tok() == &Tok::Punct("-") {
            self.bump();
            true
        } else {
            false
        };
        let exp_pos = self.pos();
        let Tok::Number(text) = self.tok().clone() else {
            let tok = self.tok().clone();
            return Err(self.expected("an integer exponent", &tok));
        };
        self.bump();
        let Some(mag) = parse_plain_u128(&text) else {
            return Err(Error::new(
                exp_pos,
                "a unit exponent must be a whole number",
            ));
        };
        let exp = if negative {
            i32::try_from(mag)
                .ok()
                .and_then(|v| v.checked_neg())
                .ok_or_else(|| Error::new(exp_pos, "unit exponent is out of range"))?
        } else {
            i32::try_from(mag).map_err(|_| Error::new(exp_pos, "unit exponent is out of range"))?
        };
        Ok(UnitExpr::Pow(Box::new(base), exp, op_pos))
    }

    /// Parses an atomic unit expression: `"1"`, `[ IDENT "." ] IDENT`, or `"(" unit_expr ")"`.
    fn unit_atom(&mut self) -> Result<UnitExpr, Error> {
        let pos = self.pos();
        match self.tok().clone() {
            Tok::Number(text) if parse_plain_u128(&text) == Some(1) => {
                self.bump();
                Ok(UnitExpr::One(pos))
            }
            Tok::Ident(mut name) => {
                self.bump();
                if self.tok() == &Tok::Punct(".") {
                    self.bump();
                    let (member, member_pos) = self.ident("a unit's name")?;
                    name = self.qualify_type(name, pos, member, member_pos);
                }
                Ok(UnitExpr::Name(name, pos))
            }
            Tok::Punct("(") => {
                self.bump();
                let inner = self.unit_expr()?;
                self.expect_punct(")", "`)`")?;
                Ok(inner)
            }
            tok => Err(self.expected("a unit name or `1`", &tok)),
        }
    }
}

/// Whether `name` is a built-in numeric type name that can carry a unit
/// annotation.
pub(super) fn is_numeric_type_name(name: &str) -> bool {
    matches!(
        name,
        "f16"
            | "bf16"
            | "f32"
            | "f64"
            | "Int"
            | "Nat"
            | "Pos"
            | "Byte"
            | "i8"
            | "i16"
            | "i32"
            | "i64"
            | "i128"
            | "u8"
            | "u16"
            | "u32"
            | "u64"
            | "u128"
    )
}

impl Parser<'_> {
    /// Parses a `<unit_expr>` annotation directly attached (with no whitespace)
    /// to a numeric or range type whose last token ended at `end_pos`.
    ///
    /// In function return-type position (`in_return_type`), a spaceless `<...>`
    /// that is a valid effect list on a non-numeric type (such as
    /// `-> str<Console>` or `-> Name< Console >`), or that has whitespace after
    /// `<` or a `,` between names (such as `-> Int< Console >` or
    /// `-> Int<Console, Alloc>`), is left unconsumed for `effects()`.
    pub(super) fn parse_unit_annotation(
        &mut self,
        end_pos: Pos,
        is_numeric: bool,
        in_return_type: bool,
    ) -> Result<Option<Box<UnitExpr>>, Error> {
        if self.tok() != &Tok::Punct("<") || self.pos() != end_pos {
            return Ok(None);
        }
        if in_return_type && self.effects_at(self.at) {
            if !is_numeric {
                return Ok(None);
            }
            let space_after_lt = self.tokens.get(self.at + 1).is_some_and(|next| {
                next.pos
                    != Pos {
                        line: end_pos.line,
                        col: end_pos.col + 1,
                    }
            });
            let has_comma = self.effect_list_has_comma(self.at);
            if space_after_lt || has_comma {
                return Ok(None);
            }
        }
        self.bump(); // `<`
        let expr = self.unit_expr()?;
        self.expect_punct(">", "`>`")?;
        Ok(Some(Box::new(expr)))
    }

    /// Whether the `<...>` starting at `at` contains a `,` before its matching
    /// `>`, which only an effect list can have.
    fn effect_list_has_comma(&self, at: usize) -> bool {
        let mut i = at + 1;
        while let Some(tok) = self.tokens.get(i) {
            match &tok.tok {
                Tok::Punct(",") => return true,
                Tok::Punct(">") | Tok::Eof => return false,
                _ => i += 1,
            }
        }
        false
    }
}
