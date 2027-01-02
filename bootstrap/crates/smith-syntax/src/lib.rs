//! Standalone zero-dependency syntax front-end for Smith: diagnostics
//! positions/errors, comment extraction, lexer, parser, AST nodes/traversals,
//! and binary AST codec.

pub mod ast;
pub mod ast_codec;
pub mod codec;
pub mod comments;
pub mod diag;
pub mod lexer;
pub mod parser;

#[cfg(test)]
mod tests {
    use crate::{ast, ast_codec, comments, diag, lexer, parser};

    #[test]
    fn lex_parse_and_ast_codec_round_trip() {
        let src = b"// Adds two numbers.\nfn add(a: i64, b: i64) -> i64 {\n    x = a + b\n    x\n}\n\nstruct Point {\n    x: i64\n    y: i64\n}\n";
        let tokens = lexer::lex(src).expect("lex should succeed");
        assert!(!tokens.is_empty());

        let file = parser::parse(&tokens).expect("parse should succeed");
        assert_eq!(file.functions.len(), 1);
        assert_eq!(file.structs.len(), 1);

        let stmts = ast::statements(&file.functions[0].body);
        assert_eq!(stmts.len(), 2);

        let encoded = ast_codec::encode_file_bytes(&file);
        let decoded = ast_codec::decode_file_bytes(&encoded).expect("decode should succeed");
        assert_eq!(decoded, file);

        // Truncated bytes must fail gracefully without panicking.
        assert!(ast_codec::decode_file_bytes(&encoded[..encoded.len() / 2]).is_none());
    }

    #[test]
    fn normalized_user_module_round_trip_shifts_lines() {
        let src = b"fn main() {\n    x = 1\n}\n";
        let tokens = lexer::lex(src).expect("lex should succeed");
        let file = parser::parse(&tokens).expect("parse should succeed");

        let encoded_file = ast_codec::encode_file_normalized(&file, 0);
        let span = (diag::Pos { line: 1, col: 1 }, diag::Pos { line: 3, col: 1 });
        let payload = ast_codec::encode_user_module_from_encoded(&encoded_file, &[span]);
        let decoded = ast_codec::decode_user_module(&payload, 1000).expect("decode should succeed");

        assert_eq!(decoded.file.functions[0].pos.line, 1001);
        assert_eq!(decoded.verified_spans[0].0.line, 1001);
        assert_eq!(decoded.verified_spans[0].1.line, 1003);
        assert_eq!(decoded.encoded_file, encoded_file);
    }

    #[test]
    fn comments_and_diag_rendering_work_standalone() {
        let src = "// Greets a caller.\ngreet() {}\n";
        assert_eq!(comments::above(src, 2), "Greets a caller.");
        assert!(comments::starts_line(src, 2, 1));

        let err = diag::Error::new(diag::Pos { line: 2, col: 1 }, "example error")
            .with_fix("try something else");
        let rendered =
            diag::render_with("example.smith", src.as_bytes(), &[err], &|_| String::new());
        assert!(rendered.contains("example.smith:2:1: example error"));
        assert!(rendered.contains("fix: try something else"));
    }
}
