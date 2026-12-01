//! How a module's names are written in the file that holds every module: the
//! names a module does not list are written with the module after them, and
//! the tokens of a module are rewritten to say so.

use std::collections::{HashMap, HashSet};

/// The tokens with each name written through an imported module collapsed to
/// the name the module defines it as.
pub(super) fn renamed_tokens(
    tokens: &[crate::lexer::Token],
    through: &HashMap<String, HashMap<String, String>>,
) -> Vec<crate::lexer::Token> {
    use crate::lexer::{Piece, Tok, Token};
    if through.is_empty() {
        return tokens.to_vec();
    }
    let mut out: Vec<Token> = Vec::with_capacity(tokens.len());
    let mut skip = 0usize;
    for (i, t) in tokens.iter().enumerate() {
        if skip > 0 {
            skip -= 1;
            continue;
        }
        let tok = match &t.tok {
            Tok::Ident(name) => {
                let after_dot = matches!(
                    out.last(),
                    Some(Token {
                        tok: Tok::Punct("."),
                        ..
                    })
                );
                let member = match (tokens.get(i + 1), tokens.get(i + 2)) {
                    (
                        Some(Token {
                            tok: Tok::Punct("."),
                            ..
                        }),
                        Some(Token {
                            tok: Tok::Ident(member),
                            ..
                        }),
                    ) if !after_dot => through.get(name).and_then(|names| names.get(member)),
                    _ => None,
                };
                match member {
                    Some(to) => {
                        skip = 2;
                        Tok::Ident(to.clone())
                    }
                    None => t.tok.clone(),
                }
            }
            Tok::Interp(pieces) => Tok::Interp(
                pieces
                    .iter()
                    .map(|p| match p {
                        Piece::Expr(inner) => Piece::Expr(renamed_tokens(inner, through)),
                        text => text.clone(),
                    })
                    .collect(),
            ),
            other => other.clone(),
        };
        out.push(Token {
            tok,
            pos: t.pos,
            note: t.note.clone(),
        });
    }
    out
}

/// What a name a module defines is written as in the file: as the file that
/// is built names it with `as`, as it is when the file lists it or the
/// compiler builds it, or with the module after it.
pub(super) fn own_final<S: std::hash::BuildHasher>(
    module: &str,
    aliased: &[(String, String)],
    kept: &HashSet<String, S>,
    name: &str,
) -> String {
    match aliased.iter().find(|(from, _)| from == name) {
        Some((_, alias)) => alias.clone(),
        None if kept.contains(name) => name.to_string(),
        None => format!("{name}@{module}"),
    }
}

/// What one module of the file calls what, kept for the checker to ask: the
/// module's name, whether it is of the standard library, the names it writes
/// as they are, the names the file that is built gives its names with `as`,
/// what it lists from other modules, and which of the names it writes are
/// types. The module that is read whole and the one that is read item by item
/// both answer from it, so that a name is written one way only.
pub(super) struct Naming {
    /// The module's name.
    pub(super) name: String,
    /// The module's number, which its places are at.
    pub(super) number: usize,
    /// Whether the module is of the standard library, whose names that start
    /// with `__` are the compiler's and are not renamed.
    pub(super) standard: bool,
    /// The names the module writes as they are.
    pub(super) kept: super::Set<String>,
    /// The names the file that is built lists from this module, as they are.
    pub(super) entry_imported: Vec<String>,
    /// The names the file that is built gives the module's names with `as`.
    pub(super) aliased: Vec<(String, String)>,
    /// What the module lists from other modules, as it writes each, as the
    /// file writes it, and the number of the module it is from.
    pub(super) imports: Vec<(String, String, usize)>,
    /// The numbers of the modules it imports whole, which it writes a name of
    /// with the module before it, and lists nothing from.
    pub(super) whole: Vec<usize>,
    /// The names the module lists that are the names of structs, enums, or
    /// traits, and, when the module is read whole, those it defines. A type is
    /// written as the module wrote it, and found by what the module calls it.
    pub(super) types: super::Set<String>,
}

impl Naming {
    /// What a name the module defines is written as in the file: as the file
    /// that is built names it with `as`, as it is when the module writes it so
    /// or the compiler builds it, or with the module after it.
    pub(super) fn final_name(&self, name: &str) -> String {
        match self.aliased.iter().find(|(from, _)| from == name) {
            Some((_, alias)) => alias.clone(),
            None if self.kept.contains(name) => name.to_string(),
            None => format!("{name}@{}", self.name),
        }
    }

    /// The names, as the module writes them, that the name as the file writes
    /// it may be, among those the module defines, and among those it lists
    /// from other modules when `listed` says so.
    pub(super) fn originals<'n>(&'n self, written: &'n str, listed: bool) -> Vec<&'n str> {
        let mut found: Vec<&str> = Vec::new();
        if let Some((name, module)) = written.split_once('@') {
            if module == self.name {
                found.push(name);
            }
        } else if self.kept.contains(written) {
            found.push(written);
        }
        found.extend(
            (self.aliased.iter())
                .filter(|(_, alias)| alias == written)
                .map(|(from, _)| from.as_str()),
        );
        if listed {
            found.extend(
                (self.imports.iter())
                    .filter(|(_, to, _)| to == written)
                    .map(|(from, _, _)| from.as_str()),
            );
        }
        found
    }

    /// What the name of a struct, an enum, or a trait the module defines, as
    /// the module wrote it, is called in the file.
    pub(super) fn own_key<'n>(&self, name: &'n str) -> std::borrow::Cow<'n, str> {
        use std::borrow::Cow;
        if self.standard && name.starts_with("__") {
            return Cow::Borrowed(name);
        }
        match self.aliased.iter().find(|(from, _)| from == name) {
            Some((_, alias)) => Cow::Owned(alias.clone()),
            None if self.kept.contains(name) => Cow::Borrowed(name),
            None => Cow::Owned(format!("{name}@{}", self.name)),
        }
    }
}

/// What each module calls what, so that the name a place means is told from
/// what the module wrote there.
#[derive(Default)]
pub(super) struct Resolution {
    /// What each module calls what, by the module's number.
    pub(super) modules: Modules,
}

/// What each module calls what, by the module's number, which is small, so
/// that it is found by a place in a list and not by a hash.
#[derive(Default)]
pub(super) struct Modules(Vec<Option<std::rc::Rc<Naming>>>);

impl Modules {
    pub(super) fn get(&self, number: &usize) -> Option<&std::rc::Rc<Naming>> {
        self.0.get(*number)?.as_ref()
    }

    pub(super) fn insert(&mut self, number: usize, naming: std::rc::Rc<Naming>) {
        if self.0.len() <= number {
            self.0.resize(number + 1, None);
        }
        self.0[number] = Some(naming);
    }
}

impl<'m> IntoIterator for &'m Modules {
    type Item = (usize, &'m std::rc::Rc<Naming>);
    type IntoIter = Box<dyn Iterator<Item = (usize, &'m std::rc::Rc<Naming>)> + 'm>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(
            (self.0.iter().enumerate()).filter_map(|(number, m)| m.as_ref().map(|m| (number, m))),
        )
    }
}

impl Resolution {
    /// A place as a person reads it: the line and the column in the file, and
    /// for a place in a module the module's file before them, so that a place
    /// in the library never shows as the number it is kept by.
    pub(super) fn shown(&self, pos: crate::diag::Pos) -> String {
        if pos.line < super::STEP {
            return format!("{}:{}", pos.line, pos.col);
        }
        let line = pos.line % super::STEP;
        match self.modules.get(&(pos.line / super::STEP)) {
            Some(m) if m.standard => {
                format!("{}.smith:{line}:{}", m.name.replace('.', "/"), pos.col)
            }
            Some(m) => format!("{}:{line}:{}", m.name, pos.col),
            None => format!("{line}:{}", pos.col),
        }
    }

    /// What the name of a struct, an enum, or a trait that is defined at `pos`
    /// is called in the file that holds every module.
    pub(super) fn def_key<'n>(
        &self,
        pos: crate::diag::Pos,
        name: &'n str,
    ) -> std::borrow::Cow<'n, str> {
        // The file and the prelude write every name as it is.
        if pos.line < super::STEP {
            return std::borrow::Cow::Borrowed(name);
        }
        match self.modules.get(&(pos.line / super::STEP)) {
            Some(module) => module.own_key(name),
            None => std::borrow::Cow::Borrowed(name),
        }
    }

    /// What `get` finds for the name `text` at `pos`, without making the key as
    /// a string unless it is very long.
    pub(super) fn find<R>(
        &self,
        pos: crate::diag::Pos,
        text: &str,
        get: &dyn Fn(&str) -> Option<R>,
    ) -> Option<R> {
        // The file that is built writes each name as it is.
        if pos.line < super::STEP {
            return get(text);
        }
        let Some(module) = self.modules.get(&(pos.line / super::STEP)) else {
            return get(text);
        };
        if let Some((_, to, _)) = module.imports.iter().find(|(from, _, _)| from == text) {
            return get(to);
        }
        if module.standard && text.starts_with("__") {
            return get(text);
        }
        // The name the module defines it as, made in a buffer, which is the
        // name of most of what a module calls that is not listed: one that the
        // file writes as it is, or with `as`, is asked for after it.
        let mut buffer = [0u8; 160];
        let (a, b) = (text.as_bytes(), module.name.as_bytes());
        let n = a.len() + 1 + b.len();
        if n <= buffer.len() {
            buffer[..a.len()].copy_from_slice(a);
            buffer[a.len()] = b'@';
            buffer[a.len() + 1..n].copy_from_slice(b);
            if let Some(found) = std::str::from_utf8(&buffer[..n]).ok().and_then(get) {
                return Some(found);
            }
        } else if let Some(found) = get(&module.final_name(text)) {
            return Some(found);
        }
        match module.aliased.iter().find(|(from, _)| from == text) {
            Some((_, alias)) => get(alias).or_else(|| get(text)),
            None => get(text),
        }
    }
}
