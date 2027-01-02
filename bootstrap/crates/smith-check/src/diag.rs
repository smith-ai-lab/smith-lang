//! Errors and warnings found in a program, each at a line and a column, and
//! how they are written out. A warning is written in the form an error is.

pub use smith_syntax::diag::{Error, Pos, render_with, text, width};

/// Writes errors in the one form the compiler prints. Each error gives its
/// place, what is wrong, the line of source with a mark under the place, and
/// a `fix:` line when it has advice. The result ends with a line break.
pub fn render(file: &str, source: &[u8], errors: &[Error]) -> String {
    render_with(file, source, errors, &|module| {
        crate::library_text(module).to_string()
    })
}
