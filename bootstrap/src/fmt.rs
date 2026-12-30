//! Canonical code formatter for Smith source files (`smith fmt`).
//!
//! Formatting validates the input through the lexer and parser before rewriting
//! whitespace and indentation, so invalid source is never modified and valid
//! source keeps every token and comment intact.

use std::borrow::Cow;

use crate::diag::Error;
use crate::{lexer, parser, values};

/// Keywords of Smith, matching `lexer::KEYWORDS`.
const KEYWORDS: &[&str] = &[
    "and", "as", "break", "derive", "effect", "effects", "else", "ensures", "enum", "fn", "for",
    "if", "impl", "in", "is", "loop", "match", "mut", "not", "or", "out", "pub", "requires",
    "return", "struct", "take", "trait", "try", "use", "with", "without",
];

/// Punctuation and operators, longest first, matching `lexer::PUNCTUATION`.
const PUNCTUATION: &[&str] = &[
    "..", "->", "+=", "-=", "*=", "/=", "==", "!=", "<=", ">=", "(", ")", "[", "]", "{", "}", ",",
    ":", ".", "=", "<", ">", "+", "-", "*", "/", "@", "^", "!", "%", ";", "|>", "??",
];

/// Formats a Smith source file into its canonical form.
///
/// Line endings (`\r\n` and `\r`) are normalized to `\n` before validation.
/// Returns the lexer or parser errors in source order if the file is not valid
/// Smith syntax or not valid UTF-8.
pub fn format(source: &[u8]) -> Result<String, Vec<Error>> {
    let Ok(text) = std::str::from_utf8(source) else {
        return Err(in_order(lexer::lex(source).unwrap_err()));
    };
    let normalized: Cow<'_, str> = if text.contains('\r') {
        Cow::Owned(normalize_line_endings(text))
    } else {
        Cow::Borrowed(text)
    };
    let mut tokens = lexer::lex(normalized.as_bytes()).map_err(in_order)?;
    if let Some((mut base_tokens, val_errors, _)) = values::module_alone(&normalized, 0) {
        if !val_errors.is_empty() {
            return Err(in_order(val_errors));
        }
        prepare_validation_tokens(&mut base_tokens);
        let _ = parser::parse_library(&base_tokens).map_err(in_order)?;
    } else {
        prepare_validation_tokens(&mut tokens);
        let _ = parser::parse_library(&tokens).map_err(in_order)?;
    }
    Ok(format_validated(&normalized))
}

/// Prepares a token copy for standalone `parser::parse_library` validation:
/// 1. The parser reserves `false` and `true` except when `enum bool` is read at
///    line 0 (as the compiler does for `std/prelude.smith`).
/// 2. Cross-module value-parameterized types like `linear.Linear[4, 2]` are
///    normally expanded by `values.rs` using imported module signatures; in
///    standalone single-file formatting, replace bare numeric type arguments
///    (not range bounds `a..b`) inside `Type[...]` with placeholder type names
///    so `parse_library` validates the rest of the file cleanly.
fn prepare_validation_tokens(tokens: &mut [lexer::Token]) {
    let mut i = 0;
    while i < tokens.len() {
        // 1. Allow `false` / `true` cases inside `enum bool { ... }`.
        if i + 2 < tokens.len()
            && tokens[i].tok == lexer::Tok::Keyword("enum")
            && matches!(&tokens[i + 1].tok, lexer::Tok::Ident(name) if name == "bool")
        {
            let mut j = i + 2;
            while j < tokens.len() && tokens[j].tok != lexer::Tok::Punct("{") {
                j += 1;
            }
            if j < tokens.len() {
                j += 1;
                while j < tokens.len() && tokens[j].tok != lexer::Tok::Punct("}") {
                    if matches!(&tokens[j].tok, lexer::Tok::Ident(name) if name == "false" || name == "true")
                    {
                        tokens[j].pos.line = 0;
                    }
                    j += 1;
                }
            }
            i = j + 1;
            continue;
        }

        // 2. Replace bare numeric arguments in `UpperIdent[...]` (e.g. `Linear[4, 2]`).
        if i + 1 < tokens.len()
            && matches!(&tokens[i].tok, lexer::Tok::Ident(name) if name.starts_with(|c: char| c.is_ascii_uppercase()))
            && tokens[i + 1].tok == lexer::Tok::Punct("[")
        {
            let mut depth = 1usize;
            let mut j = i + 2;
            while j < tokens.len() && depth > 0 {
                match &tokens[j].tok {
                    lexer::Tok::Punct("[") => depth += 1,
                    lexer::Tok::Punct("]") => depth -= 1,
                    lexer::Tok::Number(_) if depth == 1 => {
                        let prev_ok = matches!(tokens[j - 1].tok, lexer::Tok::Punct("[" | ","));
                        let next_ok = j + 1 < tokens.len()
                            && matches!(tokens[j + 1].tok, lexer::Tok::Punct("," | "]"));
                        if prev_ok && next_ok {
                            tokens[j].tok = lexer::Tok::Ident("_fmt_val".to_string());
                        }
                    }
                    _ => {}
                }
                j += 1;
            }
        }
        i += 1;
    }
}

/// Normalizes `\r\n` and standalone `\r` to `\n`.
pub fn normalize_line_endings(text: &str) -> String {
    let mut out = String::with_capacity(text.len());
    let mut chars = text.chars().peekable();
    while let Some(c) = chars.next() {
        if c == '\r' {
            if chars.peek() == Some(&'\n') {
                chars.next();
            }
            out.push('\n');
        } else {
            out.push(c);
        }
    }
    out
}

fn in_order(mut errors: Vec<Error>) -> Vec<Error> {
    errors.sort_by_key(|e| (e.pos.line, e.pos.col));
    errors.dedup_by(|a, b| a.pos == b.pos && a.message == b.message);
    errors
}

#[derive(Clone, Debug)]
enum SourceLine<'a> {
    Blank,
    Comment(&'a str),
    Code(Vec<RawTok<'a>>),
}

#[derive(Clone, Debug)]
enum RawTok<'a> {
    Ident(&'a str),
    Keyword(&'static str),
    /// Numbers, character literals, plain strings, and raw strings kept verbatim.
    Literal(&'a str),
    /// Interpolated string broken into verbatim text slices and expression tokens.
    Interp(Vec<RawPiece<'a>>),
    Punct(&'static str),
}

#[derive(Clone, Debug)]
enum RawPiece<'a> {
    Text(&'a str),
    Expr(Vec<RawTok<'a>>),
}

impl RawTok<'_> {
    fn is_punct(&self, p: &str) -> bool {
        matches!(self, RawTok::Punct(s) if *s == p)
    }

    fn is_keyword(&self, kw: &str) -> bool {
        matches!(self, RawTok::Keyword(k) if *k == kw)
    }

    fn is_closing_delim(&self) -> Option<char> {
        match self {
            RawTok::Punct("}") => Some('}'),
            RawTok::Punct(")") => Some(')'),
            RawTok::Punct("]") => Some(']'),
            _ => None,
        }
    }

    fn is_opening_delim(&self) -> Option<char> {
        match self {
            RawTok::Punct("{") => Some('{'),
            RawTok::Punct("(") => Some('('),
            RawTok::Punct("[") => Some('['),
            _ => None,
        }
    }

    fn is_word_or_literal(&self) -> bool {
        matches!(
            self,
            RawTok::Ident(_) | RawTok::Keyword(_) | RawTok::Literal(_) | RawTok::Interp(_)
        )
    }

    fn ends_value(&self) -> bool {
        matches!(
            self,
            RawTok::Ident(_)
                | RawTok::Literal(_)
                | RawTok::Interp(_)
                | RawTok::Punct(")" | "]" | "}")
        )
    }
}

#[derive(Clone, Copy, Debug)]
struct OpenDelim {
    kind: char,
    base_indent: usize,
    body_indent: usize,
    is_impl_generics: bool,
}

fn matching_open(close: char) -> char {
    match close {
        '}' => '{',
        ')' => '(',
        ']' => '[',
        _ => close,
    }
}

fn format_validated(text: &str) -> String {
    let raw_lines: Vec<SourceLine<'_>> = text.split('\n').map(tokenize_line).collect();

    // Trim leading and trailing blank lines and collapse runs of blank lines to one.
    let first = raw_lines
        .iter()
        .position(|l| !matches!(l, SourceLine::Blank));
    let Some(first) = first else {
        return String::new();
    };
    let last = raw_lines
        .iter()
        .rposition(|l| !matches!(l, SourceLine::Blank))
        .unwrap();

    let mut lines: Vec<&SourceLine<'_>> = Vec::with_capacity(last - first + 1);
    let mut prev_blank = false;
    for line in &raw_lines[first..=last] {
        if matches!(line, SourceLine::Blank) {
            if !prev_blank {
                lines.push(line);
                prev_blank = true;
            }
        } else {
            lines.push(line);
            prev_blank = false;
        }
    }

    let mut out = String::with_capacity(text.len() + 1);
    let mut open_stack: Vec<OpenDelim> = Vec::new();
    let mut in_continuation = false;

    for (idx, line) in lines.iter().enumerate() {
        match line {
            SourceLine::Blank => {
                out.push('\n');
                in_continuation = false;
            }
            SourceLine::Comment(comment) => {
                let base = open_stack.last().map_or(0, |d| d.body_indent);
                let next_is_cont = next_code_is_continuation(&lines[idx + 1..]);
                let indent = if next_is_cont || in_continuation {
                    base + 1
                } else {
                    base
                };
                push_indent(&mut out, indent);
                out.push_str(comment);
                out.push('\n');
            }
            SourceLine::Code(tokens) => {
                // Pop any leading closing delimiters so the line aligns with
                // the opener of the outermost delimiter it closes.
                let mut leading_closes = 0usize;
                let mut dedented_indent = None;
                let mut leading_closed_impl_generics: Vec<bool> = Vec::new();
                while leading_closes < tokens.len() {
                    if let Some(close) = tokens[leading_closes].is_closing_delim() {
                        let expected = matching_open(close);
                        let popped = pop_matching(&mut open_stack, expected);
                        if let Some(open) = popped {
                            dedented_indent = Some(open.base_indent);
                            leading_closed_impl_generics.push(open.is_impl_generics);
                        } else {
                            leading_closed_impl_generics.push(false);
                        }
                        leading_closes += 1;
                    } else {
                        break;
                    }
                }

                let line_indent = if let Some(indent) = dedented_indent {
                    indent
                } else {
                    let base = open_stack.last().map_or(0, |d| d.body_indent);
                    if starts_continuation(tokens) || in_continuation {
                        base + 1
                    } else {
                        base
                    }
                };

                push_indent(&mut out, line_indent);
                let effect_angles = mark_effect_angles(tokens);
                format_inline_tokens(
                    tokens,
                    &effect_angles,
                    &leading_closed_impl_generics,
                    &mut out,
                );
                out.push('\n');

                // Update open delimiter stack for tokens after leading closes.
                for (i, tok) in tokens.iter().enumerate().skip(leading_closes) {
                    if let Some(open) = tok.is_opening_delim() {
                        let is_impl_generics =
                            open == '[' && i > 0 && tokens[i - 1].is_keyword("impl");
                        open_stack.push(OpenDelim {
                            kind: open,
                            base_indent: line_indent,
                            body_indent: line_indent + 1,
                            is_impl_generics,
                        });
                    } else if let Some(close) = tok.is_closing_delim() {
                        pop_matching(&mut open_stack, matching_open(close));
                    }
                }

                in_continuation = ends_with_continuation(tokens, &effect_angles);
            }
        }
    }

    out
}

fn pop_matching(stack: &mut Vec<OpenDelim>, expected_open: char) -> Option<OpenDelim> {
    if stack.last().is_some_and(|d| d.kind == expected_open) {
        stack.pop()
    } else {
        None
    }
}

fn push_indent(out: &mut String, level: usize) {
    for _ in 0..level {
        out.push_str("  ");
    }
}

fn next_code_is_continuation(rest: &[&SourceLine<'_>]) -> bool {
    for line in rest {
        match line {
            SourceLine::Comment(_) => continue,
            SourceLine::Blank => return false,
            SourceLine::Code(tokens) => return starts_continuation(tokens),
        }
    }
    false
}

fn starts_continuation(tokens: &[RawTok<'_>]) -> bool {
    matches!(
        tokens.first(),
        Some(RawTok::Keyword(
            "requires" | "ensures" | "decreases" | "invariant"
        )) | Some(RawTok::Punct("|>"))
    )
}

fn ends_with_continuation(tokens: &[RawTok<'_>], effect_angles: &[bool]) -> bool {
    let Some(last) = tokens.last() else {
        return false;
    };
    let last_idx = tokens.len() - 1;
    if effect_angles[last_idx] {
        return false;
    }
    matches!(
        last,
        RawTok::Keyword("and" | "or")
            | RawTok::Punct(
                "+" | "-"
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
                    | "|>"
                    | "??"
                    | "="
                    | "+="
                    | "-="
                    | "*="
                    | "/="
                    | "->"
            )
    )
}

/// Marks `<` and `>` tokens that delimit an effect list (`<Console, Alloc>`),
/// distinguishing them from comparison operators (`a < b`).
fn mark_effect_angles(tokens: &[RawTok<'_>]) -> Vec<bool> {
    let mut marks = vec![false; tokens.len()];
    let is_effects_def = matches!(
        tokens,
        [RawTok::Keyword("effects"), ..] | [RawTok::Keyword("pub"), RawTok::Keyword("effects"), ..]
    );
    let mut i = 0;
    while i < tokens.len() {
        if tokens[i].is_punct("<")
            && let Some(close) = match_effect_list(tokens, i, is_effects_def)
        {
            marks[i] = true;
            marks[close] = true;
            i = close + 1;
            continue;
        }
        i += 1;
    }
    marks
}

fn match_effect_list(tokens: &[RawTok<'_>], open: usize, is_effects_def: bool) -> Option<usize> {
    // Check what precedes `<`.
    if open > 0 {
        let prev = &tokens[open - 1];
        let valid_prev = matches!(prev, RawTok::Punct(")" | "]") | RawTok::Ident(_))
            || (is_effects_def && prev.is_punct("="));
        if !valid_prev {
            return None;
        }
    } else if !is_effects_def {
        return None;
    }

    // Parse `[IDENT "."] IDENT { "," [IDENT "."] IDENT } [ "," ] ">"`
    let mut j = open + 1;
    let mut count = 0usize;
    loop {
        if j >= tokens.len() {
            return None;
        }
        if tokens[j].is_punct(">") {
            if count == 0 {
                return None;
            }
            break;
        }
        // Effect item: IDENT or IDENT.IDENT
        if !matches!(tokens[j], RawTok::Ident(_)) {
            return None;
        }
        j += 1;
        if j < tokens.len() && tokens[j].is_punct(".") {
            j += 1;
            if j >= tokens.len() || !matches!(tokens[j], RawTok::Ident(_)) {
                return None;
            }
            j += 1;
        }
        count += 1;
        if j < tokens.len() && tokens[j].is_punct(",") {
            j += 1;
        } else if j < tokens.len() && tokens[j].is_punct(">") {
            break;
        } else {
            return None;
        }
    }

    // Check what follows `>`: an effect list is never followed by an operand.
    let valid_next = matches!(
        tokens.get(j + 1),
        None | Some(RawTok::Punct("{" | "," | ")" | "]" | "="))
            | Some(RawTok::Keyword("requires" | "ensures" | "decreases"))
    );
    valid_next.then_some(j)
}

fn format_inline_tokens(
    tokens: &[RawTok<'_>],
    effect_angles: &[bool],
    leading_closed_impl_generics: &[bool],
    out: &mut String,
) {
    let is_use_line = tokens.first().is_some_and(|t| t.is_keyword("use"));
    // Track `[` opened on this line to know whether a closing `]` belongs to `impl[...]`.
    let mut bracket_is_impl: Vec<bool> = Vec::new();
    let mut prev_was_unary_minus = false;

    for i in 0..tokens.len() {
        let curr = &tokens[i];
        let curr_is_effect = effect_angles[i];

        // Determine if `prev` was a `]` closing `impl[...]`.
        let prev_closed_impl_generics = if i > 0 && tokens[i - 1].is_punct("]") {
            if i - 1 < leading_closed_impl_generics.len() {
                leading_closed_impl_generics[i - 1]
            } else {
                // Popped when we processed `tokens[i - 1]`; handled via `last_closed_impl` below.
                false
            }
        } else {
            false
        };
        let _ = prev_closed_impl_generics;

        // Track whether the immediately preceding token was a `]` closing `impl[...]`.
        let prev_is_impl_close = if i > 0 && tokens[i - 1].is_punct("]") {
            if i - 1 < leading_closed_impl_generics.len() {
                leading_closed_impl_generics[i - 1]
            } else {
                // Check inline matching `[` for `tokens[i - 1]`.
                inline_bracket_was_impl(tokens, i - 1)
            }
        } else {
            false
        };

        if i > 0 {
            let prev = &tokens[i - 1];
            let prev_is_effect = effect_angles[i - 1];
            if needs_space(
                prev,
                prev_is_effect,
                prev_was_unary_minus,
                prev_is_impl_close,
                curr,
                curr_is_effect,
                is_use_line,
            ) {
                out.push(' ');
            }
        }

        // Update unary-minus state for the NEXT iteration.
        prev_was_unary_minus = curr.is_punct("-") && is_unary_minus(tokens, i);

        if curr.is_punct("[") {
            let is_impl = i > 0 && tokens[i - 1].is_keyword("impl");
            bracket_is_impl.push(is_impl);
        } else if curr.is_punct("]") {
            bracket_is_impl.pop();
        }

        emit_token(curr, out);
    }
}

/// Returns true if the `]` at `close_idx` matches an inline `[` on the same
/// line whose preceding token is `impl`.
fn inline_bracket_was_impl(tokens: &[RawTok<'_>], close_idx: usize) -> bool {
    let mut depth = 0usize;
    for j in (0..=close_idx).rev() {
        if tokens[j].is_punct("]") {
            depth += 1;
        } else if tokens[j].is_punct("[") {
            depth -= 1;
            if depth == 0 {
                return j > 0 && tokens[j - 1].is_keyword("impl");
            }
        }
    }
    false
}

fn is_unary_minus(tokens: &[RawTok<'_>], idx: usize) -> bool {
    if idx == 0 {
        return true;
    }
    !tokens[idx - 1].ends_value()
}

fn needs_space(
    prev: &RawTok<'_>,
    prev_is_effect: bool,
    prev_was_unary_minus: bool,
    prev_is_impl_close: bool,
    curr: &RawTok<'_>,
    curr_is_effect: bool,
    is_use_line: bool,
) -> bool {
    // Never space after `(`, `[`, `.`, `..`, `!`, unary `-`, or effect `<`.
    if matches!(prev, RawTok::Punct("(" | "[" | "." | ".." | "!"))
        || prev_was_unary_minus
        || (prev.is_punct("<") && prev_is_effect)
    {
        return false;
    }

    // Never space before `)`, `]`, `,`, `:`, `;`, or effect `>`.
    if matches!(curr, RawTok::Punct(")" | "]" | "," | ":" | ";"))
        || (curr.is_punct(">") && curr_is_effect)
    {
        return false;
    }

    // Opening `{`: no space directly after `(` or `[` (handled above); space otherwise.
    if curr.is_punct("{") {
        return true;
    }

    // Inside single-line `{ ... }`: always one space after `{` and before `}`.
    if prev.is_punct("{") || curr.is_punct("}") {
        return true;
    }

    // `.` is member access (no space) after a value-ending token, and leading-dot
    // enum case (space) after keywords/operators/delimiters.
    if curr.is_punct(".") {
        return !prev.ends_value();
    }

    // `..` is tight after a value-ending token (`0..n`, `a..b`, `s[i..j]`),
    // and spaced after keywords/operators/commas (`in ..`, `, ..`).
    if curr.is_punct("..") {
        return !prev.ends_value();
    }

    // `(`:
    if curr.is_punct("(") {
        if is_use_line {
            return true;
        }
        return !matches!(
            prev,
            RawTok::Ident(_) | RawTok::Punct(")" | "]") | RawTok::Keyword("fn")
        );
    }

    // `[`:
    if curr.is_punct("[") {
        return !matches!(
            prev,
            RawTok::Ident(_) | RawTok::Punct(")" | "]") | RawTok::Keyword("impl" | "fn")
        );
    }

    // After `]`: `[n]f32` has no space between `]` and the element type `Ident`,
    // whereas `impl[T] Foo[T]` has a space after `]`.
    if prev.is_punct("]") && matches!(curr, RawTok::Ident(_)) {
        return prev_is_impl_close;
    }

    // Everything else (words, literals, binary operators, arrows, effect `<` before,
    // effect `>` after, `,`/`:`/`;` after, `}` after) gets a single space.
    let _ = prev.is_word_or_literal();
    true
}

fn emit_token(tok: &RawTok<'_>, out: &mut String) {
    match tok {
        RawTok::Ident(s) | RawTok::Literal(s) => out.push_str(s),
        RawTok::Keyword(kw) => out.push_str(kw),
        RawTok::Punct(p) => out.push_str(p),
        RawTok::Interp(pieces) => {
            out.push('"');
            for piece in pieces {
                match piece {
                    RawPiece::Text(t) => out.push_str(t),
                    RawPiece::Expr(expr_tokens) => {
                        out.push('{');
                        let angles = mark_effect_angles(expr_tokens);
                        format_inline_tokens(expr_tokens, &angles, &[], out);
                        out.push('}');
                    }
                }
            }
            out.push('"');
        }
    }
}

/// Tokenizes a single validated source line into `Blank`, `Comment`, or `Code`.
fn tokenize_line(line: &str) -> SourceLine<'_> {
    let trimmed = line.trim_start_matches([' ', '\t']);
    if trimmed.is_empty() {
        return SourceLine::Blank;
    }
    if trimmed.starts_with("//") {
        return SourceLine::Comment(trimmed.trim_end_matches([' ', '\t']));
    }
    let mut scanner = LineScanner { rest: trimmed };
    let tokens = scanner.scan_all();
    SourceLine::Code(tokens)
}

struct LineScanner<'a> {
    rest: &'a str,
}

impl<'a> LineScanner<'a> {
    fn peek(&self) -> Option<char> {
        self.rest.chars().next()
    }

    fn peek_second(&self) -> Option<char> {
        self.rest.chars().nth(1)
    }

    fn bump(&mut self) -> Option<char> {
        let c = self.peek()?;
        self.rest = &self.rest[c.len_utf8()..];
        Some(c)
    }

    fn skip_spaces(&mut self) {
        while matches!(self.peek(), Some(' ' | '\t')) {
            self.bump();
        }
    }

    fn take_while(&mut self, keep: impl Fn(char) -> bool) -> &'a str {
        let before = self.rest;
        while let Some(c) = self.peek() {
            if !keep(c) {
                break;
            }
            self.bump();
        }
        &before[..before.len() - self.rest.len()]
    }

    fn scan_all(&mut self) -> Vec<RawTok<'a>> {
        let mut tokens = Vec::new();
        loop {
            self.skip_spaces();
            let Some(c) = self.peek() else {
                break;
            };
            tokens.push(self.scan_one(c));
        }
        tokens
    }

    fn scan_one(&mut self, c: char) -> RawTok<'a> {
        match c {
            '"' => self.scan_string(),
            '#' => {
                let hashes = self.rest.bytes().take_while(|&b| b == b'#').count();
                if self.rest.as_bytes().get(hashes) == Some(&b'"') {
                    self.scan_raw_string(hashes)
                } else {
                    self.scan_punct()
                }
            }
            '\'' => self.scan_char(),
            'a'..='z' | 'A'..='Z' | '_' => self.scan_word(),
            '0'..='9' => self.scan_number(),
            _ => self.scan_punct(),
        }
    }

    fn scan_word(&mut self) -> RawTok<'a> {
        let word = self.take_while(|c| c.is_ascii_alphanumeric() || c == '_');
        match KEYWORDS.iter().find(|k| **k == word) {
            Some(kw) => RawTok::Keyword(kw),
            None => RawTok::Ident(word),
        }
    }

    fn scan_number(&mut self) -> RawTok<'a> {
        let before = self.rest;
        let word = |c: char| c.is_ascii_alphanumeric() || c == '_';
        self.take_while(word);
        if self.peek() == Some('.') && self.peek_second().is_some_and(|c| c.is_ascii_digit()) {
            self.bump();
            self.take_while(word);
        }
        let so_far = &before[..before.len() - self.rest.len()];
        if so_far.ends_with(['e', 'E'])
            && !so_far.starts_with("0x")
            && matches!(self.peek(), Some('+' | '-'))
            && self.peek_second().is_some_and(|c| c.is_ascii_digit())
        {
            self.bump();
            self.take_while(word);
        }
        let text = &before[..before.len() - self.rest.len()];
        RawTok::Literal(text)
    }

    fn scan_char(&mut self) -> RawTok<'a> {
        let before = self.rest;
        self.bump(); // opening '\''
        if self.peek() == Some('\\') {
            self.bump();
            self.bump();
        } else {
            self.bump();
        }
        if self.peek() == Some('\'') {
            self.bump();
        }
        RawTok::Literal(&before[..before.len() - self.rest.len()])
    }

    fn scan_raw_string(&mut self, hashes: usize) -> RawTok<'a> {
        let before = self.rest;
        for _ in 0..=hashes {
            self.bump();
        }
        while let Some(c) = self.peek() {
            if c == '"'
                && self
                    .rest
                    .as_bytes()
                    .get(1..1 + hashes)
                    .is_some_and(|s| s.iter().all(|&b| b == b'#'))
            {
                for _ in 0..=hashes {
                    self.bump();
                }
                break;
            }
            self.bump();
        }
        RawTok::Literal(&before[..before.len() - self.rest.len()])
    }

    fn scan_string(&mut self) -> RawTok<'a> {
        let whole_start = self.rest;
        self.bump(); // opening '"'
        let mut pieces: Vec<RawPiece<'a>> = Vec::new();
        let mut text_start = self.rest;
        let mut has_interp = false;

        while let Some(c) = self.peek() {
            match c {
                '"' => {
                    let slice = &text_start[..text_start.len() - self.rest.len()];
                    self.bump();
                    if !has_interp {
                        let whole = &whole_start[..whole_start.len() - self.rest.len()];
                        return RawTok::Literal(whole);
                    }
                    if !slice.is_empty() {
                        pieces.push(RawPiece::Text(slice));
                    }
                    return RawTok::Interp(pieces);
                }
                '\\' => {
                    self.bump();
                    self.bump();
                }
                '{' => {
                    has_interp = true;
                    let slice = &text_start[..text_start.len() - self.rest.len()];
                    if !slice.is_empty() {
                        pieces.push(RawPiece::Text(slice));
                    }
                    self.bump(); // '{'
                    let expr_tokens = self.scan_interp_expr();
                    pieces.push(RawPiece::Expr(expr_tokens));
                    text_start = self.rest;
                }
                _ => {
                    self.bump();
                }
            }
        }
        let whole = &whole_start[..whole_start.len() - self.rest.len()];
        RawTok::Literal(whole)
    }

    fn scan_interp_expr(&mut self) -> Vec<RawTok<'a>> {
        let mut tokens = Vec::new();
        let mut depth = 0usize;
        loop {
            self.skip_spaces();
            let Some(c) = self.peek() else {
                break;
            };
            if c == '}' && depth == 0 {
                self.bump();
                break;
            }
            if c == '{' {
                depth += 1;
            } else if c == '}' {
                depth -= 1;
            }
            tokens.push(self.scan_one(c));
        }
        tokens
    }

    fn scan_punct(&mut self) -> RawTok<'a> {
        let p = PUNCTUATION
            .iter()
            .find(|p| self.rest.starts_with(**p))
            .copied()
            .expect("validated Smith source only contains known punctuation");
        self.rest = &self.rest[p.len()..];
        RawTok::Punct(p)
    }
}
