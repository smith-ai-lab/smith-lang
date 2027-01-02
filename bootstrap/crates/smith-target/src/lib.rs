//! Standalone code generation and target backends for Smith: native x86-64
//! and AArch64 codegen, WebAssembly and Component Model emission, Metal and
//! Vulkan GPU shader/runtime support, ELF/Mach-O/PE/static-archive writers, C
//! header emission, and the native windowing runtime.
//!
//! Zero external dependencies (depends strictly on local `smith-scalar`), and
//! zero dependency on `smith-syntax` or the type-checker.

use smith_scalar::scalar;
use smith_scalar::sha256;
use smith_scalar::work;

pub mod target;

#[cfg(test)]
mod tests {
    use smith_scalar::scalar::{
        self, Binary, Bits, Builder, Compare, Constant, Datum, Op, Place, Program, Type, names,
    };

    use crate::target::{self, Target, validate_component, wasm_component};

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
    fn emits_every_target_deterministically_from_scalar_program() {
        let program = scalar::passes(&sample_program());
        assert_eq!(scalar::check(&program), Ok(()));
        let names: Vec<String> = program.functions.iter().map(|f| f.name.clone()).collect();

        for &t in Target::ALL {
            let (first, parts) = t.emit_parts(&program);
            let second = t.emit(&program);
            assert!(
                !first.is_empty(),
                "target {} produced empty output",
                t.name()
            );
            assert_eq!(
                first,
                second,
                "target {} output must be deterministic",
                t.name()
            );
            assert!(
                !parts.is_empty(),
                "target {} produced empty executable map parts",
                t.name()
            );
            let map_text = target::map(&names, &parts);
            assert!(
                !map_text.is_empty(),
                "target {} produced empty executable map text",
                t.name()
            );
            if t.is_component() {
                let spec = wasm_component::default_spec(&program);
                let compiled = wasm_component::emit_with_spec(&program, &spec);
                assert_eq!(compiled.bytes, first);
                validate_component(&compiled.bytes)
                    .expect("emitted component binary must validate");
            }
        }
    }
}
