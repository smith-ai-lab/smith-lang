//! Tests for lowering decoded core bytecode modules to Smith's scalar IR,
//! verifying well-formedness, native machine-code compilation across all
//! native targets, and bit-exact execution on both the scalar evaluator and
//! the host machine.

use std::fs;
use std::process::Command;

use smith::bytecode_decode::{
    BlockType, Export, ExportKind, FuncBody, FuncType, Instr, LocalDecl, ValType, WasmModule,
};
use smith::bytecode_lower::{LoweredModule, lower_module, lower_to_program};
use smith::scalar::{self, Bits, Builder, FloatBits, Function, Program, Type};
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_lower_integer_ops_and_comparisons",
        bytecode_lower_integer_ops_and_comparisons,
    ),
    (
        "bytecode_lower_float_ops_and_conversions",
        bytecode_lower_float_ops_and_conversions,
    ),
    (
        "bytecode_lower_locals_calls_and_recursion",
        bytecode_lower_locals_calls_and_recursion,
    ),
    (
        "bytecode_lower_structured_control_flow_and_multivalue",
        bytecode_lower_structured_control_flow_and_multivalue,
    ),
    ("bytecode_lower_traps_in_eval", bytecode_lower_traps_in_eval),
    (
        "bytecode_lower_compiles_for_all_native_targets",
        bytecode_lower_compiles_for_all_native_targets,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "bytecode_lower_native_execution_matches_eval_and_reference",
        bytecode_lower_native_execution_matches_eval_and_reference,
    ),
    (
        "bytecode_lower_native_traps_exit_nonzero",
        bytecode_lower_native_traps_exit_nonzero,
    ),
];

fn native_targets() -> Vec<Target> {
    Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
        .collect()
}

type FuncDef<'a> = (u32, Vec<LocalDecl>, Vec<Instr>, Option<&'a str>);

/// Helper to build a decoded module with defined functions and exports.
fn make_module(types: Vec<FuncType>, funcs: Vec<FuncDef<'_>>) -> WasmModule {
    let mut module = WasmModule {
        types,
        ..WasmModule::default()
    };
    for (idx, (type_idx, locals, mut body, export)) in funcs.into_iter().enumerate() {
        body.push(Instr::End);
        module.functions.push(type_idx);
        module.codes.push(FuncBody { locals, body });
        if let Some(name) = export {
            module.exports.push(Export {
                name: name.to_string(),
                kind: ExportKind::Func,
                index: idx as u32,
            });
        }
    }
    module
}

/// Lowers `module`, checks `scalar::check`, and returns the `Program` + export map.
fn lower_and_check(module: &WasmModule) -> (Program, LoweredModule) {
    let lowered = lower_module(module).unwrap_or_else(|e| panic!("lower failed: {e}"));
    let program = lowered.clone().into_program();
    scalar::check(&program).unwrap_or_else(|e| panic!("scalar::check failed: {e:?}"));
    let optimized = scalar::passes(&program);
    scalar::check(&optimized).unwrap_or_else(|e| panic!("scalar::check after passes failed: {e:?}"));
    (program, lowered)
}

/// Wraps a lowered module with a `main() -> ()` harness that invokes a list of
/// `(export_name, arg_constants)` calls and writes the raw little-endian bytes
/// of every returned value to stdout.
enum ConstArg {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

fn wrap_with_stdout_harness(
    lowered: &LoweredModule,
    invocations: &[(&str, Vec<ConstArg>)],
) -> Program {
    let mut functions = lowered.functions.clone();
    let mut b = Builder::new();
    let buf = b.emit(scalar::Op::Frame { bytes: 8 }, &[Type::Address])[0];

    for (name, args) in invocations {
        let fn_idx = lowered
            .export_index(name)
            .unwrap_or_else(|| panic!("missing export `{name}`"));
        let result_types = functions[fn_idx].results.clone();
        let arg_vals: Vec<_> = args
            .iter()
            .map(|a| match *a {
                ConstArg::I32(v) => b.int(Bits::B32, u64::from(v as u32)),
                ConstArg::I64(v) => b.int(Bits::B64, v as u64),
                ConstArg::F32(v) => b.float(FloatBits::F32, u64::from(v.to_bits())),
                ConstArg::F64(v) => b.float(FloatBits::F64, v.to_bits()),
            })
            .collect();
        let results = b.call(fn_idx, arg_vals, &result_types);
        for (val, ty) in results.into_iter().zip(result_types) {
            b.store(buf, val);
            let len = b.int(Bits::B64, ty.bytes());
            b.write_output(buf, len);
        }
    }
    b.ret(Vec::new());
    let main_fn: Function = b.finish(&[]).named("main");
    let main_idx = functions.len();
    functions.push(main_fn);

    let program = Program {
        data: Vec::new(),
        functions,
        main: main_idx,
    };
    scalar::check(&program).unwrap_or_else(|e| panic!("harness scalar::check failed: {e:?}"));
    program
}

fn run_native_on_host(program: &Program, tag: &str) -> (Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    let bytes = host.emit(program);
    assert!(!bytes.is_empty(), "emitted native binary is empty");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_lower_{}_{}",
        std::process::id(),
        tag
    ));
    let _ = fs::create_dir_all(&dir);
    let bin_path = dir.join(host.executable_name(tag));
    fs::write(&bin_path, &bytes).expect("write native binary");
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        fs::set_permissions(&bin_path, fs::Permissions::from_mode(0o755))
            .expect("chmod +x native binary");
    }

    let output = crate::clock::output_within(&mut Command::new(&bin_path), true)
        .expect("run native binary");
    let _ = fs::remove_dir_all(&dir);
    (output.stdout, output.status.code().unwrap_or(-1))
}

fn i32_mod_binop(instr: Instr) -> WasmModule {
    make_module(
        vec![FuncType {
            params: vec![ValType::I32, ValType::I32],
            results: vec![ValType::I32],
        }],
        vec![(
            0,
            vec![],
            vec![Instr::LocalGet(0), Instr::LocalGet(1), instr],
            Some("f"),
        )],
    )
}

fn i64_mod_binop(instr: Instr) -> WasmModule {
    make_module(
        vec![FuncType {
            params: vec![ValType::I64, ValType::I64],
            results: vec![ValType::I64],
        }],
        vec![(
            0,
            vec![],
            vec![Instr::LocalGet(0), Instr::LocalGet(1), instr],
            Some("f"),
        )],
    )
}

fn i64_cmp_mod(instr: Instr) -> WasmModule {
    make_module(
        vec![FuncType {
            params: vec![ValType::I64, ValType::I64],
            results: vec![ValType::I32],
        }],
        vec![(
            0,
            vec![],
            vec![Instr::LocalGet(0), Instr::LocalGet(1), instr],
            Some("f"),
        )],
    )
}

fn bytecode_lower_integer_ops_and_comparisons() {
    // i32 arithmetic, bitwise, shift masking, rotl/rotr, div/rem, comparisons
    let i32_cases: Vec<(Instr, i32, i32, i32)> = vec![
        (Instr::I32Add, 20, 22, 42),
        (Instr::I32Add, i32::MAX, 1, i32::MIN),
        (Instr::I32Sub, 10, 25, -15),
        (Instr::I32Mul, -7, 6, -42),
        (Instr::I32DivS, -17, 5, -3),
        (Instr::I32DivU, -1, 2, 0x7FFF_FFFF),
        (Instr::I32RemS, -17, 5, -2),
        (Instr::I32RemS, i32::MIN, -1, 0),
        (Instr::I32RemU, -1, 10, (u32::MAX % 10) as i32),
        (Instr::I32And, 0xF0F0, 0x0FF0, 0x00F0),
        (Instr::I32Or, 0xF000, 0x000F, 0xF00F),
        (Instr::I32Xor, 0xAAAA, 0xFFFF, 0x5555),
        (Instr::I32Shl, 1, 33, 2), // shift amount masked mod 32
        (Instr::I32ShrU, -1, 33, 0x7FFF_FFFF),
        (Instr::I32ShrS, -16, 34, -4),
        (Instr::I32Rotl, 0x8000_0001u32 as i32, 1, 3),
        (Instr::I32Rotl, 0x1234_5678, 32, 0x1234_5678),
        (Instr::I32Rotr, 0x0000_0003, 1, 0x8000_0001u32 as i32),
        (Instr::I32Rotr, 0x1234_5678, 0, 0x1234_5678),
        (Instr::I32Eq, 5, 5, 1),
        (Instr::I32Eq, 5, 6, 0),
        (Instr::I32Ne, 5, 6, 1),
        (Instr::I32LtS, -1, 1, 1),
        (Instr::I32LtU, -1, 1, 0),
        (Instr::I32GtS, 1, -1, 1),
        (Instr::I32GtU, -1, 1, 1),
        (Instr::I32LeS, -5, -5, 1),
        (Instr::I32LeU, 5, 4, 0),
        (Instr::I32GeS, -1, 0, 0),
        (Instr::I32GeU, -1, 0, 1),
    ];
    for (instr, a, b, want) in i32_cases {
        let (prog, _) = lower_and_check(&i32_mod_binop(instr.clone()));
        let out = scalar::call(&prog, 0, &[u64::from(a as u32), u64::from(b as u32)]);
        assert_eq!(out, vec![u64::from(want as u32)], "failed for {instr:?}({a}, {b})");
    }

    // i32 unary: clz, ctz, popcnt, eqz, extend8_s, extend16_s
    let i32_unary: Vec<(Instr, i32, i32)> = vec![
        (Instr::I32Clz, 0, 32),
        (Instr::I32Clz, 1, 31),
        (Instr::I32Clz, i32::MIN, 0),
        (Instr::I32Clz, 0x0010_0000, 11),
        (Instr::I32Ctz, 0, 32),
        (Instr::I32Ctz, 1, 0),
        (Instr::I32Ctz, i32::MIN, 31),
        (Instr::I32Ctz, 0x0010_0000, 20),
        (Instr::I32Popcnt, 0, 0),
        (Instr::I32Popcnt, -1, 32),
        (Instr::I32Popcnt, 0x5555_5555, 16),
        (Instr::I32Eqz, 0, 1),
        (Instr::I32Eqz, 42, 0),
        (Instr::I32Extend8S, 0x80, -128),
        (Instr::I32Extend8S, 0x7F, 127),
        (Instr::I32Extend16S, 0x8000, -32768),
        (Instr::I32Extend16S, 0x7FFF, 32767),
    ];
    for (instr, a, want) in i32_unary {
        let m = make_module(
            vec![FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I32],
            }],
            vec![(0, vec![], vec![Instr::LocalGet(0), instr.clone()], Some("f"))],
        );
        let (prog, _) = lower_and_check(&m);
        let out = scalar::call(&prog, 0, &[u64::from(a as u32)]);
        assert_eq!(out, vec![u64::from(want as u32)], "failed for {instr:?}({a:#x})");
    }

    // i64 arithmetic, shift masking, rotl/rotr, rem_s(MIN, -1), clz/ctz/popcnt, extend
    let i64_cases: Vec<(Instr, i64, i64, i64)> = vec![
        (Instr::I64Add, 1_000_000_000_000, 2_000_000_000_000, 3_000_000_000_000),
        (Instr::I64Sub, 5, 12, -7),
        (Instr::I64Mul, -9, 7, -63),
        (Instr::I64DivS, -100, 9, -11),
        (Instr::I64DivU, -1, 2, i64::MAX),
        (Instr::I64RemS, i64::MIN, -1, 0),
        (Instr::I64RemU, -1, 10, (u64::MAX % 10) as i64),
        (Instr::I64Shl, 1, 65, 2),
        (Instr::I64ShrU, -1, 65, i64::MAX),
        (Instr::I64ShrS, -32, 66, -8),
        (Instr::I64Rotl, i64::MIN | 1, 1, 3),
        (Instr::I64Rotr, 3, 1, i64::MIN | 1),
    ];
    for (instr, a, b, want) in i64_cases {
        let (prog, _) = lower_and_check(&i64_mod_binop(instr.clone()));
        let out = scalar::call(&prog, 0, &[a as u64, b as u64]);
        assert_eq!(out, vec![want as u64], "failed for {instr:?}({a}, {b})");
    }

    let i64_cmps: Vec<(Instr, i64, i64, i32)> = vec![
        (Instr::I64Eq, 9, 9, 1),
        (Instr::I64Ne, 9, 8, 1),
        (Instr::I64LtS, -1, 0, 1),
        (Instr::I64LtU, -1, 0, 0),
        (Instr::I64GtS, 0, -1, 1),
        (Instr::I64GtU, -1, 0, 1),
        (Instr::I64LeS, -1, -1, 1),
        (Instr::I64LeU, 1, 2, 1),
        (Instr::I64GeS, -2, -1, 0),
        (Instr::I64GeU, -1, 1, 1),
    ];
    for (instr, a, b, want) in i64_cmps {
        let (prog, _) = lower_and_check(&i64_cmp_mod(instr.clone()));
        let out = scalar::call(&prog, 0, &[a as u64, b as u64]);
        assert_eq!(out, vec![u64::from(want as u32)], "failed for {instr:?}");
    }

    // i64 unary + wrap/extend
    let m_i64_bits = make_module(
        vec![
            FuncType { params: vec![ValType::I64], results: vec![ValType::I64] },
            FuncType { params: vec![ValType::I64], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32], results: vec![ValType::I64] },
        ],
        vec![
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Clz], Some("clz")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Ctz], Some("ctz")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Popcnt], Some("popcnt")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Extend8S], Some("ext8")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Extend16S], Some("ext16")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::I64Extend32S], Some("ext32")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::I64Eqz], Some("eqz")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::I32WrapI64], Some("wrap")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::I64ExtendI32S], Some("ext32s")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::I64ExtendI32U], Some("ext32u")),
        ],
    );
    let (prog, lowered) = lower_and_check(&m_i64_bits);
    assert_eq!(scalar::call(&prog, lowered.export_index("clz").unwrap(), &[0]), vec![64]);
    assert_eq!(scalar::call(&prog, lowered.export_index("clz").unwrap(), &[1]), vec![63]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ctz").unwrap(), &[0]), vec![64]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ctz").unwrap(), &[1u64 << 40]), vec![40]);
    assert_eq!(scalar::call(&prog, lowered.export_index("popcnt").unwrap(), &[u64::MAX]), vec![64]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ext8").unwrap(), &[0xFF]), vec![u64::MAX]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ext16").unwrap(), &[0x8000]), vec![(-32768i64) as u64]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ext32").unwrap(), &[0x8000_0000]), vec![(-2147483648i64) as u64]);
    assert_eq!(scalar::call(&prog, lowered.export_index("eqz").unwrap(), &[0]), vec![1]);
    assert_eq!(scalar::call(&prog, lowered.export_index("wrap").unwrap(), &[0x1_ABCD_1234]), vec![0xABCD_1234]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ext32s").unwrap(), &[0xFFFF_FFFF]), vec![u64::MAX]);
    assert_eq!(scalar::call(&prog, lowered.export_index("ext32u").unwrap(), &[0xFFFF_FFFF]), vec![0xFFFF_FFFF]);
}

fn bytecode_lower_float_ops_and_conversions() {
    let m = make_module(
        vec![
            FuncType { params: vec![ValType::F64, ValType::F64], results: vec![ValType::F64] },
            FuncType { params: vec![ValType::F64], results: vec![ValType::F64] },
            FuncType { params: vec![ValType::F64, ValType::F64], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::F64], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::F64], results: vec![ValType::I64] },
            FuncType { params: vec![ValType::F32], results: vec![ValType::F64] },
            FuncType { params: vec![ValType::F64], results: vec![ValType::F32] },
            FuncType { params: vec![ValType::I32], results: vec![ValType::F32] },
            FuncType { params: vec![ValType::F32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I64], results: vec![ValType::F64] },
            FuncType { params: vec![ValType::F32, ValType::F32], results: vec![ValType::F32] },
        ],
        vec![
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Add], Some("f64_add")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Sub], Some("f64_sub")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Mul], Some("f64_mul")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Div], Some("f64_div")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Min], Some("f64_min")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Max], Some("f64_max")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Copysign], Some("f64_copysign")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Abs], Some("f64_abs")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Neg], Some("f64_neg")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Ceil], Some("f64_ceil")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Floor], Some("f64_floor")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Trunc], Some("f64_trunc")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Nearest], Some("f64_nearest")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::F64Sqrt], Some("f64_sqrt")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Lt], Some("f64_lt")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Ne], Some("f64_ne")),
            (3, vec![], vec![Instr::LocalGet(0), Instr::I32TruncF64S], Some("trunc_i32_s")),
            (3, vec![], vec![Instr::LocalGet(0), Instr::I32TruncSatF64S], Some("trunc_sat_i32_s")),
            (3, vec![], vec![Instr::LocalGet(0), Instr::I32TruncSatF64U], Some("trunc_sat_i32_u")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::I64ReinterpretF64], Some("reint_i64")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::F64PromoteF32], Some("promote")),
            (6, vec![], vec![Instr::LocalGet(0), Instr::F32DemoteF64], Some("demote")),
            (7, vec![], vec![Instr::LocalGet(0), Instr::F32ConvertI32S], Some("f32_from_i32_s")),
            (8, vec![], vec![Instr::LocalGet(0), Instr::I32ReinterpretF32], Some("reint_i32")),
            (9, vec![], vec![Instr::LocalGet(0), Instr::F64ConvertI64U], Some("f64_from_i64_u")),
            (9, vec![], vec![Instr::LocalGet(0), Instr::F64ReinterpretI64], Some("reint_f64")),
            (10, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F32Min], Some("f32_min")),
            (10, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F32Max], Some("f32_max")),
        ],
    );
    let (prog, lowered) = lower_and_check(&m);

    let call1 = |name: &str, a: u64| scalar::call(&prog, lowered.export_index(name).unwrap(), &[a])[0];
    let call2 = |name: &str, a: u64, b: u64| scalar::call(&prog, lowered.export_index(name).unwrap(), &[a, b])[0];

    assert_eq!(f64::from_bits(call2("f64_add", 1.5f64.to_bits(), 2.25f64.to_bits())), 3.75);
    assert_eq!(f64::from_bits(call2("f64_sub", 5.0f64.to_bits(), 1.25f64.to_bits())), 3.75);
    assert_eq!(f64::from_bits(call2("f64_mul", 3.0f64.to_bits(), (-2.5f64).to_bits())), -7.5);
    assert_eq!(f64::from_bits(call2("f64_div", 9.0f64.to_bits(), 2.0f64.to_bits())), 4.5);

    // min / max signed zero and NaN rules
    assert_eq!(call2("f64_min", 0.0f64.to_bits(), (-0.0f64).to_bits()), (-0.0f64).to_bits());
    assert_eq!(call2("f64_max", (-0.0f64).to_bits(), 0.0f64.to_bits()), 0.0f64.to_bits());
    assert!(f64::from_bits(call2("f64_min", f64::NAN.to_bits(), 1.0f64.to_bits())).is_nan());
    assert!(f32::from_bits(call2("f32_max", u64::from(1.0f32.to_bits()), u64::from(f32::NAN.to_bits())) as u32).is_nan());
    assert_eq!(call2("f32_min", u64::from(0.0f32.to_bits()), u64::from((-0.0f32).to_bits())) as u32, (-0.0f32).to_bits());

    assert_eq!(f64::from_bits(call2("f64_copysign", 3.5f64.to_bits(), (-1.0f64).to_bits())), -3.5);
    assert_eq!(f64::from_bits(call1("f64_abs", (-4.25f64).to_bits())), 4.25);
    assert_eq!(call1("f64_neg", 0.0f64.to_bits()), (-0.0f64).to_bits());
    assert_eq!(f64::from_bits(call1("f64_ceil", 2.1f64.to_bits())), 3.0);
    assert_eq!(f64::from_bits(call1("f64_floor", 2.9f64.to_bits())), 2.0);
    assert_eq!(f64::from_bits(call1("f64_trunc", (-2.9f64).to_bits())), -2.0);
    assert_eq!(f64::from_bits(call1("f64_nearest", 2.5f64.to_bits())), 2.0);
    assert_eq!(f64::from_bits(call1("f64_nearest", 3.5f64.to_bits())), 4.0);
    assert_eq!(f64::from_bits(call1("f64_sqrt", 9.0f64.to_bits())), 3.0);

    assert_eq!(call2("f64_lt", f64::NAN.to_bits(), 1.0f64.to_bits()), 0);
    assert_eq!(call2("f64_ne", f64::NAN.to_bits(), f64::NAN.to_bits()), 1);

    assert_eq!(call1("trunc_i32_s", (-42.9f64).to_bits()), u64::from((-42i32) as u32));
    assert_eq!(call1("trunc_sat_i32_s", f64::NAN.to_bits()), 0);
    assert_eq!(call1("trunc_sat_i32_s", 1e20f64.to_bits()), u64::from(i32::MAX as u32));
    assert_eq!(call1("trunc_sat_i32_u", (-5.0f64).to_bits()), 0);
    assert_eq!(call1("reint_i64", 1.5f64.to_bits()), 1.5f64.to_bits());
    assert_eq!(call1("reint_f64", 1.5f64.to_bits()), 1.5f64.to_bits());
    assert_eq!(f64::from_bits(call1("promote", u64::from(1.25f32.to_bits()))), 1.25);
    assert_eq!(f32::from_bits(call1("demote", 1.25f64.to_bits()) as u32), 1.25);
    assert_eq!(f32::from_bits(call1("f32_from_i32_s", u64::from((-7i32) as u32)) as u32), -7.0);
    assert_eq!(call1("reint_i32", u64::from(2.5f32.to_bits())) as u32, 2.5f32.to_bits());
    assert_eq!(f64::from_bits(call1("f64_from_i64_u", 100)), 100.0);
}

fn build_calls_and_recursion_module() -> WasmModule {
    // 0: fib(n: i32) -> i32 (recursive)
    // 1: is_even(n: i32) -> i32 (mutually recursive with is_odd)
    // 2: is_odd(n: i32) -> i32
    // 3: swap_add(a: i32, b: i64) -> (i64, i32) (multi-value return + local.tee + zero-init local)
    // 4: call_multi(a: i32, b: i64) -> i64 (calls swap_add, uses select & drop)
    make_module(
        vec![
            FuncType { params: vec![ValType::I32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32, ValType::I64], results: vec![ValType::I64, ValType::I32] },
            FuncType { params: vec![ValType::I32, ValType::I64], results: vec![ValType::I64] },
        ],
        vec![
            // 0: fib
            (
                0,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::I32Const(2),
                    Instr::I32LtS,
                    Instr::If(BlockType::ValType(ValType::I32)),
                    Instr::LocalGet(0),
                    Instr::Else,
                    Instr::LocalGet(0),
                    Instr::I32Const(1),
                    Instr::I32Sub,
                    Instr::Call(0),
                    Instr::LocalGet(0),
                    Instr::I32Const(2),
                    Instr::I32Sub,
                    Instr::Call(0),
                    Instr::I32Add,
                    Instr::End,
                ],
                Some("fib"),
            ),
            // 1: is_even
            (
                0,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::I32Eqz,
                    Instr::If(BlockType::ValType(ValType::I32)),
                    Instr::I32Const(1),
                    Instr::Else,
                    Instr::LocalGet(0),
                    Instr::I32Const(1),
                    Instr::I32Sub,
                    Instr::Call(2),
                    Instr::End,
                ],
                Some("is_even"),
            ),
            // 2: is_odd
            (
                0,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::I32Eqz,
                    Instr::If(BlockType::ValType(ValType::I32)),
                    Instr::I32Const(0),
                    Instr::Else,
                    Instr::LocalGet(0),
                    Instr::I32Const(1),
                    Instr::I32Sub,
                    Instr::Call(1),
                    Instr::End,
                ],
                Some("is_odd"),
            ),
            // 3: swap_add (local 2 is zero-init i32, local 3 is zero-init i64)
            (
                1,
                vec![
                    LocalDecl { count: 1, val_type: ValType::I32 },
                    LocalDecl { count: 1, val_type: ValType::I64 },
                ],
                vec![
                    // local 3 = b + local 3 (which starts at 0) + 10
                    Instr::LocalGet(1),
                    Instr::LocalGet(3),
                    Instr::I64Add,
                    Instr::I64Const(10),
                    Instr::I64Add,
                    Instr::LocalTee(3),
                    // push (a + local 2 + 1)
                    Instr::LocalGet(0),
                    Instr::LocalGet(2),
                    Instr::I32Add,
                    Instr::I32Const(1),
                    Instr::I32Add,
                ],
                Some("swap_add"),
            ),
            // 4: call_multi: calls swap_add(a, b) -> (x: i64, y: i32); uses select + drop
            (
                2,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::Call(3), // stack: [x: i64, y: i32]
                    Instr::I32Const(999),
                    Instr::Drop,
                    Instr::I64ExtendI32S, // stack: [x: i64, y as i64]
                    Instr::LocalGet(0),   // cond
                    Instr::SelectTyped(vec![ValType::I64]),
                ],
                Some("call_multi"),
            ),
        ],
    )
}

fn bytecode_lower_locals_calls_and_recursion() {
    let m = build_calls_and_recursion_module();
    let (prog, lowered) = lower_and_check(&m);

    assert_eq!(scalar::call(&prog, lowered.export_index("fib").unwrap(), &[0]), vec![0]);
    assert_eq!(scalar::call(&prog, lowered.export_index("fib").unwrap(), &[1]), vec![1]);
    assert_eq!(scalar::call(&prog, lowered.export_index("fib").unwrap(), &[10]), vec![55]);

    assert_eq!(scalar::call(&prog, lowered.export_index("is_even").unwrap(), &[8]), vec![1]);
    assert_eq!(scalar::call(&prog, lowered.export_index("is_even").unwrap(), &[7]), vec![0]);
    assert_eq!(scalar::call(&prog, lowered.export_index("is_odd").unwrap(), &[7]), vec![1]);

    assert_eq!(
        scalar::call(&prog, lowered.export_index("swap_add").unwrap(), &[5, 100]),
        vec![110, 6]
    );
    assert_eq!(
        scalar::call(&prog, lowered.export_index("call_multi").unwrap(), &[1, 100]),
        vec![110]
    );
    assert_eq!(
        scalar::call(&prog, lowered.export_index("call_multi").unwrap(), &[0, 100]),
        vec![1]
    );
}

fn build_control_flow_module() -> WasmModule {
    // 0: sum_loop(n: i32) -> i32: loop-carried locals with br_if and br
    // 1: dispatch(k: i32) -> i32: br_table with 3 targets + default + unreachable dead code
    // 2: multivalue_block(x: i32) -> i32: block (param i32) (result i32 i32), if without else, early return
    // 3: br_if_func(x: i32) -> i32: br_if targeting outermost function frame
    make_module(
        vec![
            FuncType { params: vec![ValType::I32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32], results: vec![ValType::I32, ValType::I32] },
        ],
        vec![
            // 0: sum_loop(n) = 1 + 2 + ... + n
            (
                0,
                vec![LocalDecl { count: 2, val_type: ValType::I32 }], // local 1 = acc, local 2 = i
                vec![
                    Instr::Block(BlockType::Empty),
                    Instr::Loop(BlockType::Empty),
                    Instr::LocalGet(2),
                    Instr::LocalGet(0),
                    Instr::I32GtS,
                    Instr::BrIf(1), // break out of block
                    Instr::LocalGet(1),
                    Instr::LocalGet(2),
                    Instr::I32Add,
                    Instr::LocalSet(1),
                    Instr::LocalGet(2),
                    Instr::I32Const(1),
                    Instr::I32Add,
                    Instr::LocalSet(2),
                    Instr::Br(0), // continue loop
                    // Dead code after unconditional br
                    Instr::I32Const(999),
                    Instr::Drop,
                    Instr::End,
                    Instr::End,
                    Instr::LocalGet(1),
                ],
                Some("sum_loop"),
            ),
            // 1: br_table dispatch
            (
                0,
                vec![],
                vec![
                    Instr::Block(BlockType::Empty),
                    Instr::Block(BlockType::Empty),
                    Instr::Block(BlockType::Empty),
                    Instr::Block(BlockType::Empty),
                    Instr::LocalGet(0),
                    Instr::BrTable {
                        targets: vec![0, 1, 2],
                        default: 3,
                    },
                    // Dead nested block after br_table
                    Instr::Block(BlockType::Empty),
                    Instr::Unreachable,
                    Instr::End,
                    Instr::End,
                    Instr::I32Const(10),
                    Instr::Return,
                    Instr::End,
                    Instr::I32Const(20),
                    Instr::Return,
                    Instr::End,
                    Instr::I32Const(30),
                    Instr::Return,
                    Instr::End,
                    Instr::I32Const(99),
                ],
                Some("dispatch"),
            ),
            // 2: multi-value block + if without else
            (
                0,
                vec![LocalDecl { count: 1, val_type: ValType::I32 }], // local 1 = bonus
                vec![
                    Instr::LocalGet(0),
                    Instr::I32Const(0),
                    Instr::I32GtS,
                    Instr::If(BlockType::Empty),
                    Instr::I32Const(5),
                    Instr::LocalSet(1),
                    Instr::End,
                    // multi-value block (param i32) -> (i32, i32)
                    Instr::LocalGet(0),
                    Instr::Block(BlockType::TypeIdx(1)),
                    Instr::LocalGet(1),
                    Instr::End,
                    Instr::I32Add,
                ],
                Some("multivalue_block"),
            ),
            // 3: br_if targeting function frame directly
            (
                0,
                vec![],
                vec![
                    Instr::I32Const(77),
                    Instr::LocalGet(0),
                    Instr::BrIf(0), // returns 77 if x != 0; else leaves 77 on stack!
                    Instr::I32Const(1),
                    Instr::I32Add, // 78 when x == 0
                ],
                Some("br_if_func"),
            ),
        ],
    )
}

fn bytecode_lower_structured_control_flow_and_multivalue() {
    let m = build_control_flow_module();
    let (prog, lowered) = lower_and_check(&m);

    assert_eq!(scalar::call(&prog, lowered.export_index("sum_loop").unwrap(), &[0]), vec![0]);
    assert_eq!(scalar::call(&prog, lowered.export_index("sum_loop").unwrap(), &[10]), vec![55]);

    assert_eq!(scalar::call(&prog, lowered.export_index("dispatch").unwrap(), &[0]), vec![10]);
    assert_eq!(scalar::call(&prog, lowered.export_index("dispatch").unwrap(), &[1]), vec![20]);
    assert_eq!(scalar::call(&prog, lowered.export_index("dispatch").unwrap(), &[2]), vec![30]);
    assert_eq!(scalar::call(&prog, lowered.export_index("dispatch").unwrap(), &[3]), vec![99]);
    assert_eq!(scalar::call(&prog, lowered.export_index("dispatch").unwrap(), &[100]), vec![99]);

    assert_eq!(scalar::call(&prog, lowered.export_index("multivalue_block").unwrap(), &[4]), vec![9]);
    assert_eq!(scalar::call(&prog, lowered.export_index("multivalue_block").unwrap(), &[0]), vec![0]);

    assert_eq!(scalar::call(&prog, lowered.export_index("br_if_func").unwrap(), &[1]), vec![77]);
    assert_eq!(scalar::call(&prog, lowered.export_index("br_if_func").unwrap(), &[0]), vec![78]);
}

fn build_trap_programs() -> Vec<(&'static str, Program)> {
    let cases: Vec<(&'static str, Vec<Instr>)> = vec![
        ("trap_unreachable", vec![Instr::Unreachable]),
        (
            "trap_i32_div_s_zero",
            vec![Instr::I32Const(10), Instr::I32Const(0), Instr::I32DivS, Instr::Drop],
        ),
        (
            "trap_i32_div_u_zero",
            vec![Instr::I32Const(10), Instr::I32Const(0), Instr::I32DivU, Instr::Drop],
        ),
        (
            "trap_i32_rem_s_zero",
            vec![Instr::I32Const(10), Instr::I32Const(0), Instr::I32RemS, Instr::Drop],
        ),
        (
            "trap_i32_div_s_overflow",
            vec![Instr::I32Const(i32::MIN), Instr::I32Const(-1), Instr::I32DivS, Instr::Drop],
        ),
        (
            "trap_i64_div_s_overflow",
            vec![Instr::I64Const(i64::MIN), Instr::I64Const(-1), Instr::I64DivS, Instr::Drop],
        ),
        (
            "trap_trunc_nan",
            vec![Instr::F32Const(f32::NAN.to_bits()), Instr::I32TruncF32S, Instr::Drop],
        ),
        (
            "trap_trunc_neg_unsigned",
            vec![Instr::F64Const((-1.0f64).to_bits()), Instr::I32TruncF64U, Instr::Drop],
        ),
    ];

    cases
        .into_iter()
        .map(|(name, body)| {
            let m = make_module(
                vec![FuncType { params: vec![], results: vec![] }],
                vec![(0, vec![], body, Some("main"))],
            );
            let prog = lower_to_program(&m).unwrap_or_else(|e| panic!("{name}: {e}"));
            scalar::check(&prog).unwrap_or_else(|e| panic!("{name}: scalar::check {e:?}"));
            (name, prog)
        })
        .collect()
}

fn bytecode_lower_traps_in_eval() {
    for (name, prog) in build_trap_programs() {
        let outcome = scalar::run(&prog);
        assert_eq!(outcome.status, 1, "{name} should trap with status 1");
    }
}

fn bytecode_lower_compiles_for_all_native_targets() {
    let targets = native_targets();
    assert!(!targets.is_empty(), "expected native targets");

    let (_, calls_mod) = lower_and_check(&build_calls_and_recursion_module());
    let calls_prog = wrap_with_stdout_harness(
        &calls_mod,
        &[
            ("fib", vec![ConstArg::I32(10)]),
            ("is_even", vec![ConstArg::I32(8)]),
            ("call_multi", vec![ConstArg::I32(1), ConstArg::I64(50)]),
        ],
    );

    let (_, cf_mod) = lower_and_check(&build_control_flow_module());
    let cf_prog = wrap_with_stdout_harness(
        &cf_mod,
        &[
            ("sum_loop", vec![ConstArg::I32(10)]),
            ("dispatch", vec![ConstArg::I32(2)]),
            ("multivalue_block", vec![ConstArg::I32(4)]),
            ("br_if_func", vec![ConstArg::I32(0)]),
        ],
    );

    for target in targets {
        for prog in [&calls_prog, &cf_prog] {
            let exe = target.emit(prog);
            assert!(
                !exe.is_empty(),
                "target {} emitted empty executable",
                target.name()
            );
        }
    }
}

fn bytecode_lower_native_execution_matches_eval_and_reference() {
    // Combine arithmetic, recursion, loops, branches, br_table, multi-value,
    // floats, and conversions into native host binaries and verify stdout
    // matches BOTH `scalar::run` and reference expected bytes.
    let (_, calls_mod) = lower_and_check(&build_calls_and_recursion_module());
    let calls_prog = wrap_with_stdout_harness(
        &calls_mod,
        &[
            ("fib", vec![ConstArg::I32(12)]),
            ("is_even", vec![ConstArg::I32(9)]),
            ("is_odd", vec![ConstArg::I32(9)]),
            ("swap_add", vec![ConstArg::I32(7), ConstArg::I64(30)]),
            ("call_multi", vec![ConstArg::I32(1), ConstArg::I64(30)]),
            ("call_multi", vec![ConstArg::I32(0), ConstArg::I64(30)]),
        ],
    );
    let eval_calls = scalar::run(&calls_prog);
    assert_eq!(eval_calls.status, 0);
    let (native_stdout, native_status) = run_native_on_host(&calls_prog, "calls");
    assert_eq!(native_status, 0);
    assert_eq!(native_stdout, eval_calls.stdout);

    let mut expected = Vec::new();
    expected.extend_from_slice(&144i32.to_le_bytes()); // fib(12)
    expected.extend_from_slice(&0i32.to_le_bytes()); // is_even(9)
    expected.extend_from_slice(&1i32.to_le_bytes()); // is_odd(9)
    expected.extend_from_slice(&40i64.to_le_bytes()); // swap_add(7, 30).0
    expected.extend_from_slice(&8i32.to_le_bytes()); // swap_add(7, 30).1
    expected.extend_from_slice(&40i64.to_le_bytes()); // call_multi(1, 30)
    expected.extend_from_slice(&1i64.to_le_bytes()); // call_multi(0, 30)
    assert_eq!(native_stdout, expected);

    // Control flow + loops + br_table
    let (_, cf_mod) = lower_and_check(&build_control_flow_module());
    let cf_prog = wrap_with_stdout_harness(
        &cf_mod,
        &[
            ("sum_loop", vec![ConstArg::I32(100)]),
            ("dispatch", vec![ConstArg::I32(0)]),
            ("dispatch", vec![ConstArg::I32(1)]),
            ("dispatch", vec![ConstArg::I32(2)]),
            ("dispatch", vec![ConstArg::I32(42)]),
            ("multivalue_block", vec![ConstArg::I32(10)]),
            ("br_if_func", vec![ConstArg::I32(1)]),
            ("br_if_func", vec![ConstArg::I32(0)]),
        ],
    );
    let eval_cf = scalar::run(&cf_prog);
    assert_eq!(eval_cf.status, 0);
    let (cf_stdout, cf_status) = run_native_on_host(&cf_prog, "cf");
    assert_eq!(cf_status, 0);
    assert_eq!(cf_stdout, eval_cf.stdout);

    let mut expected_cf = Vec::new();
    for v in [5050i32, 10, 20, 30, 99, 15, 77, 78] {
        expected_cf.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(cf_stdout, expected_cf);

    // Numeric ops (bit ops, shift masking, rotl/rotr, rem_s(MIN, -1), f32 & f64 floats)
    let numeric_mod = make_module(
        vec![
            FuncType { params: vec![ValType::I32, ValType::I32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::F64, ValType::F64], results: vec![ValType::F64] },
            FuncType { params: vec![ValType::F32, ValType::F32], results: vec![ValType::F32] },
        ],
        vec![
            (
                0,
                vec![],
                vec![
                    // (rotl(a, b) + popcnt(a) + clz(b) + ctz(b)) ^ rem_s(INT_MIN, -1)
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::I32Rotl,
                    Instr::LocalGet(0),
                    Instr::I32Popcnt,
                    Instr::I32Add,
                    Instr::LocalGet(1),
                    Instr::I32Clz,
                    Instr::I32Add,
                    Instr::LocalGet(1),
                    Instr::I32Ctz,
                    Instr::I32Add,
                    Instr::I32Const(i32::MIN),
                    Instr::I32Const(-1),
                    Instr::I32RemS,
                    Instr::I32Xor,
                ],
                Some("bits_mix"),
            ),
            (
                1,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::F64Min,
                    Instr::F64Abs,
                    Instr::F64Sqrt,
                ],
                Some("float_mix"),
            ),
            (
                2,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::F32Copysign,
                ],
                Some("f32_sign"),
            ),
        ],
    );
    let (_, num_lowered) = lower_and_check(&numeric_mod);
    let num_prog = wrap_with_stdout_harness(
        &num_lowered,
        &[
            ("bits_mix", vec![ConstArg::I32(0x0000_00F0), ConstArg::I32(4)]),
            ("float_mix", vec![ConstArg::F64(-16.0), ConstArg::F64(25.0)]),
            ("f32_sign", vec![ConstArg::F32(3.25), ConstArg::F32(-1.0)]),
        ],
    );
    let eval_num = scalar::run(&num_prog);
    assert_eq!(eval_num.status, 0);
    let (num_stdout, num_status) = run_native_on_host(&num_prog, "num");
    assert_eq!(num_status, 0);
    assert_eq!(num_stdout, eval_num.stdout);

    let want_bits: i32 = (0x0000_00F0u32.rotate_left(4) as i32) + 4 + 29 + 2;
    let mut expected_num = Vec::new();
    expected_num.extend_from_slice(&want_bits.to_le_bytes());
    expected_num.extend_from_slice(&4.0f64.to_le_bytes());
    expected_num.extend_from_slice(&(-3.25f32).to_le_bytes());
    assert_eq!(num_stdout, expected_num);
}

fn bytecode_lower_native_traps_exit_nonzero() {
    for (name, prog) in build_trap_programs() {
        let (_, status) = run_native_on_host(&prog, name);
        assert_eq!(status, 1, "native binary for {name} should exit with status 1");
    }
}
