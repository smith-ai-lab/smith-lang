//! Module scope tables: what each module imports and how items are keyed by
//! `(defining_module, name_as_defined)` without rewriting tokens or encoding
//! `name@module` table keys.

/// What one module of the file imports and how the entry file imports from it.
pub(super) struct Naming {
    /// The module's name.
    pub(super) name: String,
    /// The module's number, which its places are at.
    pub(super) number: usize,
    /// Whether the module is of the standard library.
    pub(super) standard: bool,
    /// The names the file that is built lists from this module, as they are.
    pub(super) entry_imported: Vec<String>,
    /// The names the file that is built gives this module's names with `as`:
    /// `(original_name, written_in_entry)`.
    pub(super) aliased: Vec<(String, String)>,
    /// What this module lists from other modules:
    /// `(written_here, original_name, home_module_number)`.
    pub(super) imports: Vec<(String, String, usize)>,
    /// O(1) index over `imports`: `written_here -> (home_module_number, original_name)`.
    pub(super) imports_map: super::Map<String, (usize, String)>,
}

/// What each module calls what, so that the name a place means is told from
/// what the module wrote there.
#[derive(Default)]
pub(super) struct Resolution {
    /// What each module imports, by the module's number.
    pub(super) modules: Modules,
    /// What the entry file (module 0) lists from other modules:
    /// `written_in_entry -> (home_module_number, original_name)`.
    pub(super) entry_imports: super::Map<String, (usize, String)>,
    /// File label and optional source text for each module number (entry module 0
    /// stores `None` for the text, using `File::text`).
    pub(super) sources: super::Map<usize, (String, Option<String>)>,
}

/// What each module imports, by the module's number.
#[derive(Default)]
pub(super) struct Modules(super::Map<usize, std::rc::Rc<Naming>>);

impl Modules {
    pub(super) fn get(&self, number: &usize) -> Option<&std::rc::Rc<Naming>> {
        self.0.get(number)
    }

    pub(super) fn insert(&mut self, number: usize, naming: std::rc::Rc<Naming>) {
        self.0.insert(number, naming);
    }
}

impl<'m> IntoIterator for &'m Modules {
    type Item = (usize, &'m std::rc::Rc<Naming>);
    type IntoIter = Box<dyn Iterator<Item = (usize, &'m std::rc::Rc<Naming>)> + 'm>;

    fn into_iter(self) -> Self::IntoIter {
        Box::new(self.0.iter().map(|(&number, m)| (number, m)))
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

    /// The module number for a module name (e.g. `"db.transaction"`).
    pub(super) fn module_named(&self, name: &str) -> Option<usize> {
        self.modules
            .0
            .iter()
            .find_map(|(&n, m)| (m.name == name).then_some(n))
    }

    /// If `here` imports `name` from another module, returns
    /// `(home_module_number, original_name)`.
    pub(super) fn import_of<'a>(&'a self, here: usize, name: &str) -> Option<(usize, &'a str)> {
        if here == 0 {
            return self
                .entry_imports
                .get(name)
                .map(|(home, orig)| (*home, orig.as_str()));
        }
        self.modules
            .get(&here)?
            .imports_map
            .get(name)
            .map(|(home, orig)| (*home, orig.as_str()))
    }

    /// If `name` is a qualified name produced by the parser (`member@module`),
    /// returns `(home_module_number, member)`.
    pub(super) fn qualified<'a>(&self, name: &'a str) -> Option<(usize, &'a str)> {
        let (member, module) = name.split_once('@')?;
        Some((self.module_named(module)?, member))
    }
}

/// A table of items keyed by `(defining_module_number, name_as_defined)`, with
/// prelude and entry-file items kept directly so every module sees the prelude
/// without seeing the entry file's own items.
pub(super) struct ScopeTable<'a, V> {
    prelude: super::Map<&'a str, V>,
    entry: super::Map<&'a str, V>,
    by_module: super::Map<usize, super::Map<&'a str, V>>,
}

impl<'a, V> Default for ScopeTable<'a, V> {
    fn default() -> Self {
        ScopeTable {
            prelude: super::Map::default(),
            entry: super::Map::default(),
            by_module: super::Map::default(),
        }
    }
}

impl<'a, V: Copy> ScopeTable<'a, V> {
    /// Inserts `val` under `(module_of(pos), name)` (or the prelude when
    /// `of_prelude(pos)`). The first item of a name in its module holds it.
    pub(super) fn insert(&mut self, pos: crate::diag::Pos, name: &'a str, val: V) {
        if super::of_prelude(pos) {
            self.prelude.entry(name).or_insert(val);
            return;
        }
        let m = super::module_of(pos);
        if m == 0 {
            self.entry.entry(name).or_insert(val);
        } else {
            self.by_module
                .entry(m)
                .or_default()
                .entry(name)
                .or_insert(val);
        }
    }

    /// The item defined in `module` under `name`.
    #[inline]
    pub(super) fn get_in(&self, module: usize, name: &str) -> Option<V> {
        if module == 0 {
            self.entry.get(name).copied()
        } else {
            self.by_module.get(&module)?.get(name).copied()
        }
    }

    /// The item defined in the prelude under `name`.
    #[inline]
    pub(super) fn get_prelude(&self, name: &str) -> Option<V> {
        self.prelude.get(name).copied()
    }

    /// The item defined at `pos`'s module under `name` (or prelude if
    /// `of_prelude(pos)`).
    #[inline]
    pub(super) fn get_own(&self, pos: crate::diag::Pos, name: &str) -> Option<V> {
        if super::of_prelude(pos) {
            self.get_prelude(name)
        } else {
            self.get_in(super::module_of(pos), name)
        }
    }

    /// Resolves `name` written at `pos` in its module's scope: own module,
    /// explicit imports, qualified `member@module`, then the prelude.
    #[inline]
    pub(super) fn get_at(
        &self,
        resolution: &Resolution,
        pos: crate::diag::Pos,
        name: &str,
    ) -> Option<V> {
        let here = super::module_of(pos);
        if let Some(v) = self.get_in(here, name) {
            return Some(v);
        }
        if let Some((home, orig)) = resolution.import_of(here, name)
            && let Some(v) = self.get_in(home, orig)
        {
            return Some(v);
        }
        if let Some((home, member)) = resolution.qualified(name) {
            if let Some(v) = self.get_in(home, member) {
                return Some(v);
            }
            if resolution.modules.get(&home).is_some_and(|m| {
                matches!(
                    (m.name.as_str(), member),
                    ("std.text", "Utf8Error") | ("std.bits", "Bits")
                )
            }) {
                return self.get_prelude(member);
            }
        }
        self.get_prelude(name)
    }
}
