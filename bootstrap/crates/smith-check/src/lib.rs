//! The semantic front-end of the Smith compiler: module loading, caching,
//! name resolution, type checking, verification (`arith` and proof kernel),
//! ownership analysis, compile-time value expansion, and lowering to
//! `smith_scalar::scalar::Program`.
//!
//! Depends strictly on `smith-syntax` (input) and `smith-scalar` (output),
//! with zero external dependencies and no dependency on target backends.

pub use smith_scalar::{hash, scalar, work};
pub use smith_syntax::{ast, comments, lexer, parser};

pub mod cache;
pub mod check;
pub mod component;
pub mod core;
pub mod diag;
pub mod divide;
pub mod function_args;
pub mod gpu;
pub mod hooks;
pub mod item_notes;
pub mod kernel;
pub mod timings;
pub mod values;

/// Where a project's modules are.
pub trait Source {
    /// The source of the module with a name written as in a `use`, such as
    /// `db.transaction`, or `None` when no file holds it. A module of the
    /// standard library is never asked for.
    fn source(&self, module: &str) -> Option<String>;
}

impl<F: Fn(&str) -> Option<String>> Source for F {
    fn source(&self, module: &str) -> Option<String> {
        self(module)
    }
}

/// The source of a module of the standard library, for the errors that show a
/// line of it.
#[inline]
pub fn library_text(module: &str) -> &'static str {
    check::library_text(module)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn checks_and_lowers_small_program_standalone() {
        let source = br#"use std.console (Console, print)

fn add(a: u32, b: u32) -> u32
    requires a < 100
    requires b < 100
{
    a + b
}

fn main() <Console> {
    print("{add(20, 22)}")
}
"#;
        let tokens = lexer::lex(source).expect("program lexes");
        let library = check::Library::standard();
        let file = parser::parse_with_groups(&tokens, &|p, n| library.is_module_group(p, n))
            .expect("program parses");
        let checked = check::check(file, &library).expect("program checks and lowers");
        assert!(checked.warnings.is_empty(), "unexpected warnings");
        assert!(
            scalar::check(&checked.program).is_ok(),
            "lowered scalar IR must be well-formed"
        );
        let outcome = scalar::run(&checked.program);
        assert_eq!(outcome.stdout, b"42\n");
        assert_eq!(outcome.status, 0);
    }
}
