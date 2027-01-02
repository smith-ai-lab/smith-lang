//! Standalone scalar IR, optimizer passes, evaluator, and binary scalar codec
//! for Smith.
//!
//! Zero external dependencies (depends only on local `smith-syntax` for
//! diagnostic positions/errors and binary codec primitives), and zero reverse
//! dependency on the type-checker or codegen targets.

pub mod hash;
pub mod scalar;
pub mod scalar_codec;
pub mod sha256;
pub mod structure;
pub mod work;

#[cfg(test)]
mod tests {
    use crate::scalar::{
        self, Binary, Bits, Builder, Compare, Constant, Datum, Op, Outcome, Place, Program, Type,
        names,
    };
    use crate::scalar_codec::{decode_program_bytes, encode_program_bytes};
    use crate::structure::is_structured;

    fn sample_program() -> Program {
        // Helper function: add_one(x: u64) -> u64 { x + 1 }
        let mut helper = Builder::new();
        let x = helper.params(&[Type::Int(Bits::B64)])[0];
        let one = helper.int(Bits::B64, 1);
        let sum = helper.binary(Binary::Add, x, one);
        helper.ret(vec![sum]);
        let mut helper_fn = helper.finish(&[Type::Int(Bits::B64)]);
        helper_fn.name = "add_one".to_string();
        helper_fn.blocks[0].instructions[0].at = Place {
            file: names::intern("sample.smith"),
            function: names::intern("add_one"),
            line: 2,
            col: 5,
        };

        // Main: calls add_one(40 + 1), checks == 42, writes "ok\n" to stdout, exits 0.
        let mut main = Builder::new();
        let a = main.int(Bits::B64, 40);
        let b = main.int(Bits::B64, 1);
        let arg = main.binary(Binary::Add, a, b);
        let res = main.call(0, vec![arg], &[Type::Int(Bits::B64)])[0];
        let expected = main.int(Bits::B64, 42);
        let eq = main.compare(Compare::Equal, res, expected);

        let (fail_block, _) = main.block(&[]);
        let (ok_block, _) = main.block(&[]);
        main.switch(eq, vec![(fail_block, vec![]), (ok_block, vec![])]);

        main.at(ok_block);
        let msg = main.emit(Op::Constant(Constant::Data(0)), &[Type::Address])[0];
        let len = main.int(Bits::B64, 3);
        main.write_output(msg, len);
        let zero = main.int(Bits::B8, 0);
        main.exit(zero);
        main.ret(vec![]);

        main.at(fail_block);
        let one_exit = main.int(Bits::B8, 1);
        main.exit(one_exit);
        main.ret(vec![]);

        let mut main_fn = main.finish(&[]);
        main_fn.name = "main".to_string();
        main_fn.blocks[0].instructions[0].at = Place {
            file: names::intern("sample.smith"),
            function: names::intern("main"),
            line: 6,
            col: 5,
        };

        Program {
            data: vec![Datum {
                bytes: b"ok\n".to_vec(),
                addresses: Vec::new(),
            }],
            functions: vec![helper_fn, main_fn],
            main: 1,
        }
    }

    #[test]
    fn ir_passes_eval_and_codec_round_trip() {
        let program = sample_program();
        assert_eq!(scalar::check(&program), Ok(()));
        for f in &program.functions {
            assert!(is_structured(f));
        }

        let eval_before = scalar::run(&program);
        assert_eq!(
            eval_before,
            Outcome {
                stdout: b"ok\n".to_vec(),
                status: 0,
            }
        );

        let bytes = encode_program_bytes(&program);
        let decoded = decode_program_bytes(&bytes).expect("program should decode cleanly");
        assert_eq!(decoded, program);
        assert_eq!(scalar::check(&decoded), Ok(()));

        // Truncated or trailing-garbage buffers must be rejected.
        assert!(decode_program_bytes(&bytes[..bytes.len() - 1]).is_none());
        let mut extra = bytes;
        extra.push(0);
        assert!(decode_program_bytes(&extra).is_none());

        let optimized = scalar::passes(&decoded);
        assert_eq!(scalar::check(&optimized), Ok(()));
        let eval_after = scalar::run(&optimized);
        assert_eq!(eval_after, eval_before);

        // Direct function evaluation via scalar::call.
        let values = scalar::call(&program, 0, &[41]);
        assert_eq!(values, vec![42]);
    }
}
