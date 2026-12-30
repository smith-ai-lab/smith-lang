//! Tests for lowering stateful core bytecode modules (linear memory, globals,
//! active/passive data segments, tables, active element segments,
//! `call_indirect`, and `start`) to Smith's scalar IR, verifying
//! well-formedness, trap safety, native compilation across all native targets,
//! host execution parity, and real Smith program round-trip compilation.

use std::fs;
use std::process::Command;

use smith::bytecode_decode::{
    self, DataMode, DataSegment, ElemItems, ElemMode, ElemSegment, Export, ExportKind, FuncBody,
    FuncType, Global, GlobalType, Instr, Limits, LocalDecl, MemArg, RefType, TableType, ValType,
    WasmModule,
};
use smith::bytecode_lower::{LoweredModule, lower_module, lower_to_program};
use smith::scalar::{self, Bits, Builder, FloatBits, Function, Program, Type};
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_state_memory_loads_stores_and_unaligned",
        bytecode_state_memory_loads_stores_and_unaligned,
    ),
    (
        "bytecode_state_memory_size_grow_copy_fill_init_drop",
        bytecode_state_memory_size_grow_copy_fill_init_drop,
    ),
    (
        "bytecode_state_globals_and_start_section",
        bytecode_state_globals_and_start_section,
    ),
    (
        "bytecode_state_tables_and_call_indirect",
        bytecode_state_tables_and_call_indirect,
    ),
    ("bytecode_state_traps_in_eval", bytecode_state_traps_in_eval),
    (
        "bytecode_state_compiles_for_all_native_targets",
        bytecode_state_compiles_for_all_native_targets,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "bytecode_state_native_execution_and_traps",
        bytecode_state_native_execution_and_traps,
    ),
    (
        "bytecode_state_smith_round_trip",
        bytecode_state_smith_round_trip,
    ),
];

fn native_targets() -> Vec<Target> {
    Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
        .collect()
}

fn core_bytecode_target() -> Target {
    Target::ALL
        .iter()
        .copied()
        .find(|t| !t.is_machine_code() && !t.is_component())
        .expect("core bytecode target")
}

fn memarg(offset: u32) -> MemArg {
    MemArg { align: 0, offset }
}

type FuncDef<'a> = (u32, Vec<LocalDecl>, Vec<Instr>, Option<&'a str>);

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

fn lower_and_check(module: &WasmModule) -> (Program, LoweredModule) {
    let lowered = lower_module(module).unwrap_or_else(|e| panic!("lower failed: {e}"));
    let program = lowered.clone().into_program();
    scalar::check(&program).unwrap_or_else(|e| panic!("scalar::check failed: {e:?}"));
    let optimized = scalar::passes(&program);
    scalar::check(&optimized)
        .unwrap_or_else(|e| panic!("scalar::check after passes failed: {e:?}"));
    (program, lowered)
}

enum ConstArg {
    I32(i32),
    I64(i64),
    F32(f32),
    F64(f64),
}

/// Builds a `Program` whose `main` initializes the module instance once (if
/// stateful), invokes each `(export_name, args)` in order on the shared
/// instance, and writes the raw little-endian bytes of all returned values to
/// stdout.
fn wrap_stateful_harness(
    lowered: &LoweredModule,
    invocations: &[(&str, Vec<ConstArg>)],
) -> Program {
    let mut functions = lowered.functions.clone();
    let mut b = Builder::new();
    let ctx = lowered
        .init_fn
        .map(|init_idx| b.call(init_idx, Vec::new(), &[Type::Address])[0]);
    let buf = b.emit(scalar::Op::Frame { bytes: 8 }, &[Type::Address])[0];

    for (name, args) in invocations {
        let fn_idx = lowered
            .export_index(name)
            .unwrap_or_else(|| panic!("missing export `{name}`"));
        let result_types = functions[fn_idx].results.clone();
        let mut arg_vals = Vec::with_capacity(args.len() + usize::from(ctx.is_some()));
        if let Some(c) = ctx {
            arg_vals.push(c);
        }
        for a in args {
            let v = match *a {
                ConstArg::I32(x) => b.int(Bits::B32, u64::from(x as u32)),
                ConstArg::I64(x) => b.int(Bits::B64, x as u64),
                ConstArg::F32(x) => b.float(FloatBits::F32, u64::from(x.to_bits())),
                ConstArg::F64(x) => b.float(FloatBits::F64, x.to_bits()),
            };
            arg_vals.push(v);
        }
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
        data: lowered.data.clone(),
        functions,
        main: main_idx,
    };
    scalar::check(&program).unwrap_or_else(|e| panic!("harness scalar::check failed: {e:?}"));
    program
}

fn run_native_bytes_on_host(bytes: &[u8], tag: &str) -> (Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    assert!(!bytes.is_empty(), "emitted native binary is empty");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_state_{}_{}",
        std::process::id(),
        tag
    ));
    let _ = fs::create_dir_all(&dir);
    let bin_path = dir.join(host.executable_name(tag));
    fs::write(&bin_path, bytes).expect("write native binary");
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

fn run_native_on_host(program: &Program, tag: &str) -> (Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    let bytes = host.emit(program);
    run_native_bytes_on_host(&bytes, tag)
}

fn build_memory_loads_stores_module() -> WasmModule {
    let mut m = make_module(
        vec![
            FuncType {
                params: vec![ValType::I32, ValType::I32],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32, ValType::I64],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32, ValType::F32],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32, ValType::F64],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I64],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::F32],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::F64],
            },
        ],
        vec![
            // Stores
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Store(memarg(0))], Some("st_i32")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Store8(memarg(0))], Some("st_i32_8")),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Store16(memarg(3))], Some("st_i32_16_off3")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I64Store(memarg(1))], Some("st_i64_unaligned")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I64Store8(memarg(0))], Some("st_i64_8")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I64Store16(memarg(0))], Some("st_i64_16")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I64Store32(memarg(0))], Some("st_i64_32")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F32Store(memarg(2))], Some("st_f32")),
            (3, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::F64Store(memarg(5))], Some("st_f64")),
            // Loads
            (4, vec![], vec![Instr::LocalGet(0), Instr::I32Load(memarg(0))], Some("ld_i32")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::I32Load8S(memarg(0))], Some("ld_i32_8s")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::I32Load8U(memarg(0))], Some("ld_i32_8u")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::I32Load16S(memarg(3))], Some("ld_i32_16s_off3")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::I32Load16U(memarg(3))], Some("ld_i32_16u_off3")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load(memarg(1))], Some("ld_i64_unaligned")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load8S(memarg(0))], Some("ld_i64_8s")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load8U(memarg(0))], Some("ld_i64_8u")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load16S(memarg(0))], Some("ld_i64_16s")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load16U(memarg(0))], Some("ld_i64_16u")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load32S(memarg(0))], Some("ld_i64_32s")),
            (5, vec![], vec![Instr::LocalGet(0), Instr::I64Load32U(memarg(0))], Some("ld_i64_32u")),
            (6, vec![], vec![Instr::LocalGet(0), Instr::F32Load(memarg(2))], Some("ld_f32")),
            (7, vec![], vec![Instr::LocalGet(0), Instr::F64Load(memarg(5))], Some("ld_f64")),
        ],
    );
    m.memories.push(Limits {
        min: 1,
        max: Some(4),
    });
    m
}

fn bytecode_state_memory_loads_stores_and_unaligned() {
    let m = build_memory_loads_stores_module();
    let (_, lowered) = lower_and_check(&m);

    let prog = wrap_stateful_harness(
        &lowered,
        &[
            // Zero-initialized memory check
            ("ld_i32", vec![ConstArg::I32(100)]),
            // Little-endian i32 store and narrow signed/unsigned reads
            ("st_i32", vec![ConstArg::I32(0), ConstArg::I32(0x1234_80FFu32 as i32)]),
            ("ld_i32", vec![ConstArg::I32(0)]),
            ("ld_i32_8s", vec![ConstArg::I32(0)]),
            ("ld_i32_8u", vec![ConstArg::I32(0)]),
            ("ld_i32_8s", vec![ConstArg::I32(1)]),
            ("ld_i32_8u", vec![ConstArg::I32(1)]),
            // Unaligned 16-bit store/load with memarg offset 3
            ("st_i32_16_off3", vec![ConstArg::I32(10), ConstArg::I32(0x8001u32 as i32)]),
            ("ld_i32_16s_off3", vec![ConstArg::I32(10)]),
            ("ld_i32_16u_off3", vec![ConstArg::I32(10)]),
            // Unaligned i64 store/load with memarg offset 1
            ("st_i64_unaligned", vec![ConstArg::I32(20), ConstArg::I64(0x0102_0304_8090_A0B0)]),
            ("ld_i64_unaligned", vec![ConstArg::I32(20)]),
            // Narrow i64 stores + signed/unsigned loads
            ("st_i64_8", vec![ConstArg::I32(40), ConstArg::I64(0xFF)]),
            ("ld_i64_8s", vec![ConstArg::I32(40)]),
            ("ld_i64_8u", vec![ConstArg::I32(40)]),
            ("st_i64_16", vec![ConstArg::I32(48), ConstArg::I64(0x8005)]),
            ("ld_i64_16s", vec![ConstArg::I32(48)]),
            ("ld_i64_16u", vec![ConstArg::I32(48)]),
            ("st_i64_32", vec![ConstArg::I32(56), ConstArg::I64(0x8000_0007)]),
            ("ld_i64_32s", vec![ConstArg::I32(56)]),
            ("ld_i64_32u", vec![ConstArg::I32(56)]),
            // Unaligned f32 & f64 stores/loads
            ("st_f32", vec![ConstArg::I32(70), ConstArg::F32(-12.5)]),
            ("ld_f32", vec![ConstArg::I32(70)]),
            ("st_f64", vec![ConstArg::I32(80), ConstArg::F64(3.25)]),
            ("ld_f64", vec![ConstArg::I32(80)]),
        ],
    );

    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);

    let mut want = Vec::new();
    want.extend_from_slice(&0i32.to_le_bytes());
    want.extend_from_slice(&0x1234_80FFu32.to_le_bytes());
    want.extend_from_slice(&(-1i32).to_le_bytes());
    want.extend_from_slice(&0xFFi32.to_le_bytes());
    want.extend_from_slice(&(-128i32).to_le_bytes());
    want.extend_from_slice(&0x80i32.to_le_bytes());
    want.extend_from_slice(&(-32767i32).to_le_bytes());
    want.extend_from_slice(&0x8001i32.to_le_bytes());
    want.extend_from_slice(&0x0102_0304_8090_A0B0i64.to_le_bytes());
    want.extend_from_slice(&(-1i64).to_le_bytes());
    want.extend_from_slice(&0xFFi64.to_le_bytes());
    want.extend_from_slice(&(-32763i64).to_le_bytes());
    want.extend_from_slice(&0x8005i64.to_le_bytes());
    want.extend_from_slice(&(-2147483641i64).to_le_bytes());
    want.extend_from_slice(&0x8000_0007i64.to_le_bytes());
    want.extend_from_slice(&(-12.5f32).to_le_bytes());
    want.extend_from_slice(&3.25f64.to_le_bytes());
    assert_eq!(outcome.stdout, want);
}

fn build_memory_ops_module() -> WasmModule {
    let mut m = make_module(
        vec![
            FuncType {
                params: vec![],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![ValType::I32, ValType::I32, ValType::I32],
                results: vec![],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        vec![
            (0, vec![], vec![Instr::MemorySize(0)], Some("mem_size")),
            (
                1,
                vec![],
                vec![Instr::LocalGet(0), Instr::MemoryGrow(0)],
                Some("mem_grow"),
            ),
            (
                1,
                vec![],
                vec![Instr::LocalGet(0), Instr::I32Load8U(memarg(0))],
                Some("load_u8"),
            ),
            (
                2,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::LocalGet(2),
                    Instr::MemoryFill(0),
                ],
                Some("mem_fill"),
            ),
            (
                2,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::LocalGet(2),
                    Instr::MemoryCopy {
                        dst_mem: 0,
                        src_mem: 0,
                    },
                ],
                Some("mem_copy"),
            ),
            (
                2,
                vec![],
                vec![
                    Instr::LocalGet(0),
                    Instr::LocalGet(1),
                    Instr::LocalGet(2),
                    Instr::MemoryInit {
                        data_idx: 1,
                        mem_idx: 0,
                    },
                ],
                Some("mem_init_passive"),
            ),
            (3, vec![], vec![Instr::DataDrop(1)], Some("drop_passive")),
        ],
    );
    m.memories.push(Limits {
        min: 1,
        max: Some(3),
    });
    // Global 0 = 16 (used as active data segment offset)
    m.globals.push(Global {
        ty: GlobalType {
            val_type: ValType::I32,
            mutable: false,
        },
        init: vec![Instr::I32Const(16), Instr::End],
    });
    // Data segment 0: active at offset global.get(0) = 16
    m.data.push(DataSegment {
        mode: DataMode::Active {
            mem_idx: 0,
            offset: vec![Instr::GlobalGet(0), Instr::End],
        },
        bytes: b"ABCDEF".to_vec(),
    });
    // Data segment 1: passive
    m.data.push(DataSegment {
        mode: DataMode::Passive,
        bytes: b"WXYZ".to_vec(),
    });
    m
}

fn bytecode_state_memory_size_grow_copy_fill_init_drop() {
    let m = build_memory_ops_module();
    let (_, lowered) = lower_and_check(&m);

    let prog = wrap_stateful_harness(
        &lowered,
        &[
            // Initial size = 1, active data segment at 16..22 = "ABCDEF"
            ("mem_size", vec![]),
            ("load_u8", vec![ConstArg::I32(16)]), // 'A'
            ("load_u8", vec![ConstArg::I32(21)]), // 'F'
            // Overlapping forward copy (src=16 < dst=18, len=4): "ABCDEF" -> "ABABCD"
            (
                "mem_copy",
                vec![ConstArg::I32(18), ConstArg::I32(16), ConstArg::I32(4)],
            ),
            ("load_u8", vec![ConstArg::I32(18)]), // 'A'
            ("load_u8", vec![ConstArg::I32(19)]), // 'B'
            ("load_u8", vec![ConstArg::I32(20)]), // 'C'
            ("load_u8", vec![ConstArg::I32(21)]), // 'D'
            // Fill 30..34 with 0x5A ('Z')
            (
                "mem_fill",
                vec![ConstArg::I32(30), ConstArg::I32(0x5A), ConstArg::I32(4)],
            ),
            ("load_u8", vec![ConstArg::I32(30)]),
            ("load_u8", vec![ConstArg::I32(33)]),
            // memory.init from passive segment 1 ("WXYZ") slice [1..3] ("XY") -> addr 40
            (
                "mem_init_passive",
                vec![ConstArg::I32(40), ConstArg::I32(1), ConstArg::I32(2)],
            ),
            ("load_u8", vec![ConstArg::I32(40)]), // 'X'
            ("load_u8", vec![ConstArg::I32(41)]), // 'Y'
            // data.drop(1), then 0-length memory.init still succeeds
            ("drop_passive", vec![]),
            (
                "mem_init_passive",
                vec![ConstArg::I32(40), ConstArg::I32(0), ConstArg::I32(0)],
            ),
            // memory.grow(0) -> 1; memory.grow(1) -> 1 (size now 2)
            ("mem_grow", vec![ConstArg::I32(0)]),
            ("mem_grow", vec![ConstArg::I32(1)]),
            ("mem_size", vec![]),
            // Old bytes preserved after grow, new page zero-initialized
            ("load_u8", vec![ConstArg::I32(16)]),    // 'A'
            ("load_u8", vec![ConstArg::I32(65536)]), // 0
            // Exceeding max (3) returns -1, size stays 2
            ("mem_grow", vec![ConstArg::I32(2)]),
            ("mem_size", vec![]),
            // Growing by 1 reaches max 3 and succeeds
            ("mem_grow", vec![ConstArg::I32(1)]),
            ("mem_size", vec![]),
        ],
    );

    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);

    let expected: &[i32] = &[
        1,
        b'A' as i32,
        b'F' as i32,
        b'A' as i32,
        b'B' as i32,
        b'C' as i32,
        b'D' as i32,
        0x5A,
        0x5A,
        b'X' as i32,
        b'Y' as i32,
        1,
        1,
        2,
        b'A' as i32,
        0,
        -1,
        2,
        2,
        3,
    ];
    let mut want = Vec::new();
    for v in expected {
        want.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(outcome.stdout, want);

    // 0-page initial memory growing to 1 page
    let mut zero_mem = make_module(
        vec![
            FuncType {
                params: vec![],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I32],
            },
        ],
        vec![
            (0, vec![], vec![Instr::MemorySize(0)], Some("sz")),
            (1, vec![], vec![Instr::LocalGet(0), Instr::MemoryGrow(0)], Some("grow")),
        ],
    );
    zero_mem.memories.push(Limits {
        min: 0,
        max: Some(2),
    });
    let (_, z_lowered) = lower_and_check(&zero_mem);
    let z_prog = wrap_stateful_harness(
        &z_lowered,
        &[
            ("sz", vec![]),
            ("grow", vec![ConstArg::I32(1)]),
            ("sz", vec![]),
        ],
    );
    let z_out = scalar::run(&z_prog);
    assert_eq!(z_out.status, 0);
    let mut z_want = Vec::new();
    for v in [0i32, 0, 1] {
        z_want.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(z_out.stdout, z_want);
}

fn build_globals_and_start_module() -> WasmModule {
    // Globals:
    // 0: immutable i32 = 100
    // 1: mutable i32 = global.get 0 (100), mutated by start to 150
    // 2: mutable i64 = 1000
    // 3: mutable f32 = 1.5
    // 4: mutable f64 = 2.5
    let mut m = make_module(
        vec![
            FuncType { params: vec![], results: vec![] },
            FuncType { params: vec![], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32], results: vec![] },
            FuncType { params: vec![], results: vec![ValType::I64] },
            FuncType { params: vec![ValType::I64], results: vec![] },
            FuncType { params: vec![], results: vec![ValType::F32] },
            FuncType { params: vec![], results: vec![ValType::F64] },
        ],
        vec![
            // 0: start function: global[1] += 50
            (
                0,
                vec![],
                vec![
                    Instr::GlobalGet(1),
                    Instr::I32Const(50),
                    Instr::I32Add,
                    Instr::GlobalSet(1),
                ],
                None,
            ),
            (1, vec![], vec![Instr::GlobalGet(0)], Some("get_imm")),
            (1, vec![], vec![Instr::GlobalGet(1)], Some("get_i32")),
            (2, vec![], vec![Instr::LocalGet(0), Instr::GlobalSet(1)], Some("set_i32")),
            (3, vec![], vec![Instr::GlobalGet(2)], Some("get_i64")),
            (4, vec![], vec![Instr::LocalGet(0), Instr::GlobalSet(2)], Some("set_i64")),
            (5, vec![], vec![Instr::GlobalGet(3)], Some("get_f32")),
            (6, vec![], vec![Instr::GlobalGet(4)], Some("get_f64")),
        ],
    );
    m.globals = vec![
        Global {
            ty: GlobalType { val_type: ValType::I32, mutable: false },
            init: vec![Instr::I32Const(100), Instr::End],
        },
        Global {
            ty: GlobalType { val_type: ValType::I32, mutable: true },
            init: vec![Instr::GlobalGet(0), Instr::End],
        },
        Global {
            ty: GlobalType { val_type: ValType::I64, mutable: true },
            init: vec![Instr::I64Const(1000), Instr::End],
        },
        Global {
            ty: GlobalType { val_type: ValType::F32, mutable: true },
            init: vec![Instr::F32Const(1.5f32.to_bits()), Instr::End],
        },
        Global {
            ty: GlobalType { val_type: ValType::F64, mutable: true },
            init: vec![Instr::F64Const(2.5f64.to_bits()), Instr::End],
        },
    ];
    m.start = Some(0);
    m
}

fn bytecode_state_globals_and_start_section() {
    let m = build_globals_and_start_module();
    let (_, lowered) = lower_and_check(&m);

    let prog = wrap_stateful_harness(
        &lowered,
        &[
            ("get_imm", vec![]),
            ("get_i32", vec![]), // 150 after start ran
            ("set_i32", vec![ConstArg::I32(42)]),
            ("get_i32", vec![]),
            ("get_i64", vec![]),
            ("set_i64", vec![ConstArg::I64(-9999)]),
            ("get_i64", vec![]),
            ("get_f32", vec![]),
            ("get_f64", vec![]),
        ],
    );
    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);

    let mut want = Vec::new();
    want.extend_from_slice(&100i32.to_le_bytes());
    want.extend_from_slice(&150i32.to_le_bytes());
    want.extend_from_slice(&42i32.to_le_bytes());
    want.extend_from_slice(&1000i64.to_le_bytes());
    want.extend_from_slice(&(-9999i64).to_le_bytes());
    want.extend_from_slice(&1.5f32.to_le_bytes());
    want.extend_from_slice(&2.5f64.to_le_bytes());
    assert_eq!(outcome.stdout, want);

    // Mutating an immutable global must fail lowering cleanly.
    let mut bad = make_module(
        vec![FuncType { params: vec![], results: vec![] }],
        vec![(0, vec![], vec![Instr::I32Const(1), Instr::GlobalSet(0)], Some("bad"))],
    );
    bad.globals.push(Global {
        ty: GlobalType { val_type: ValType::I32, mutable: false },
        init: vec![Instr::I32Const(0), Instr::End],
    });
    assert!(lower_module(&bad).is_err(), "global.set on immutable global must fail");

    // Stateless module with both `start` and exported `main` must run `start` first.
    let mut stateless_start = make_module(
        vec![FuncType { params: vec![], results: vec![] }],
        vec![
            (0, vec![], vec![Instr::Unreachable], None), // 0: start traps
            (0, vec![], vec![Instr::Nop], Some("main")), // 1: main succeeds
        ],
    );
    stateless_start.start = Some(0);
    let (stateless_prog, stateless_lowered) = lower_and_check(&stateless_start);
    assert!(!stateless_lowered.takes_ctx());
    let stateless_out = scalar::run(&stateless_prog);
    assert_eq!(
        stateless_out.status, 1,
        "stateless module with both start and main must run start first"
    );
}

fn build_call_indirect_module() -> WasmModule {
    // Type 0: (i32, i32) -> i32
    // Type 1: (i32, i32) -> i32  (duplicate structural signature!)
    // Type 2: (i32) -> i32       (different signature)
    // Type 3: (i32, i32, i32) -> i32 (dispatcher)
    // Type 4: () -> i32          (table.size)
    // Functions:
    // 0 (type 0): add(a, b) = a + b
    // 1 (type 1): sub(a, b) = a - b
    // 2 (type 0): mul(a, b) = a * b
    // 3 (type 2): dbl(a) = a * 2
    // 4 (type 3): dispatch(idx, a, b) = call_indirect type 1 (a, b, idx)
    // 5 (type 4): tsize() = table.size 0
    let mut m = make_module(
        vec![
            FuncType { params: vec![ValType::I32, ValType::I32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32, ValType::I32], results: vec![ValType::I32] },
            FuncType { params: vec![ValType::I32], results: vec![ValType::I32] },
            FuncType {
                params: vec![ValType::I32, ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType { params: vec![], results: vec![ValType::I32] },
        ],
        vec![
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Add], None),
            (1, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Sub], None),
            (0, vec![], vec![Instr::LocalGet(0), Instr::LocalGet(1), Instr::I32Mul], None),
            (
                2,
                vec![],
                vec![Instr::LocalGet(0), Instr::I32Const(2), Instr::I32Mul],
                None,
            ),
            (
                3,
                vec![],
                vec![
                    Instr::LocalGet(1),
                    Instr::LocalGet(2),
                    Instr::LocalGet(0),
                    Instr::CallIndirect {
                        type_idx: 1,
                        table_idx: 0,
                    },
                ],
                Some("dispatch"),
            ),
            (4, vec![], vec![Instr::TableSize(0)], Some("tsize")),
        ],
    );
    m.tables.push(TableType {
        elem_type: RefType::FuncRef,
        limits: Limits {
            min: 6,
            max: Some(6),
        },
    });
    // Slot 0 = add (type 0), Slot 1 = sub (type 1), Slot 2 = null (uninit)
    m.elements.push(ElemSegment {
        elem_type: RefType::FuncRef,
        mode: ElemMode::Active {
            table_idx: 0,
            offset: vec![Instr::I32Const(0), Instr::End],
        },
        items: ElemItems::FuncIndices(vec![0, 1]),
    });
    // Slot 3 = mul (type 0), Slot 4 = null (explicit RefNull), Slot 5 = dbl (type 2)
    m.elements.push(ElemSegment {
        elem_type: RefType::FuncRef,
        mode: ElemMode::Active {
            table_idx: 0,
            offset: vec![Instr::I32Const(3), Instr::End],
        },
        items: ElemItems::Exprs(vec![
            vec![Instr::RefFunc(2), Instr::End],
            vec![Instr::RefNull(RefType::FuncRef), Instr::End],
            vec![Instr::RefFunc(3), Instr::End],
        ]),
    });
    m
}

fn bytecode_state_tables_and_call_indirect() {
    let m = build_call_indirect_module();
    let (_, lowered) = lower_and_check(&m);

    let prog = wrap_stateful_harness(
        &lowered,
        &[
            ("tsize", vec![]),
            // Slot 0 has declared type 0, called via type 1 (structural equivalence!)
            ("dispatch", vec![ConstArg::I32(0), ConstArg::I32(10), ConstArg::I32(3)]),
            // Slot 1 has declared type 1
            ("dispatch", vec![ConstArg::I32(1), ConstArg::I32(10), ConstArg::I32(3)]),
            // Slot 3 has declared type 0 (from Exprs RefFunc)
            ("dispatch", vec![ConstArg::I32(3), ConstArg::I32(10), ConstArg::I32(3)]),
        ],
    );
    let outcome = scalar::run(&prog);
    assert_eq!(outcome.status, 0);

    let mut want = Vec::new();
    for v in [6i32, 13, 7, 30] {
        want.extend_from_slice(&v.to_le_bytes());
    }
    assert_eq!(outcome.stdout, want);
}

fn build_state_trap_programs() -> Vec<(&'static str, Program)> {
    let mut cases: Vec<(&'static str, WasmModule)> = Vec::new();

    let mem_trap = |body: Vec<Instr>, min_pages: u32| {
        let mut m = make_module(
            vec![FuncType { params: vec![], results: vec![] }],
            vec![(0, vec![], body, Some("main"))],
        );
        m.memories.push(Limits { min: min_pages, max: Some(min_pages.max(1)) });
        m
    };

    // 1. OOB i32.load at end of 1-page memory (65533 + 4 = 65537 > 65536)
    cases.push((
        "trap_load_oob_edge",
        mem_trap(vec![Instr::I32Const(65533), Instr::I32Load(memarg(0)), Instr::Drop], 1),
    ));
    // 2. OOB u32 wraparound: addr = 0xFFFF_FFFF, offset = 4 (must NOT wrap to 3!)
    cases.push((
        "trap_load_u32_wraparound",
        mem_trap(vec![Instr::I32Const(-1), Instr::I32Load(memarg(4)), Instr::Drop], 1),
    ));
    // 3. OOB store on 0-page memory
    cases.push((
        "trap_store_zero_page",
        mem_trap(vec![Instr::I32Const(0), Instr::I32Const(1), Instr::I32Store8(memarg(0))], 0),
    ));
    // 4. memory.copy OOB
    cases.push((
        "trap_memory_copy_oob",
        mem_trap(
            vec![
                Instr::I32Const(65530),
                Instr::I32Const(0),
                Instr::I32Const(10),
                Instr::MemoryCopy { dst_mem: 0, src_mem: 0 },
            ],
            1,
        ),
    ));
    // 5. memory.copy len=0 with OOB dst
    cases.push((
        "trap_memory_copy_zero_len_oob",
        mem_trap(
            vec![
                Instr::I32Const(65537),
                Instr::I32Const(0),
                Instr::I32Const(0),
                Instr::MemoryCopy { dst_mem: 0, src_mem: 0 },
            ],
            1,
        ),
    ));
    // 6. memory.fill OOB
    cases.push((
        "trap_memory_fill_oob",
        mem_trap(
            vec![
                Instr::I32Const(65535),
                Instr::I32Const(0xAA),
                Instr::I32Const(2),
                Instr::MemoryFill(0),
            ],
            1,
        ),
    ));
    // 7. memory.init after data.drop with len > 0
    {
        let mut m = mem_trap(
            vec![
                Instr::DataDrop(0),
                Instr::I32Const(0),
                Instr::I32Const(0),
                Instr::I32Const(1),
                Instr::MemoryInit { data_idx: 0, mem_idx: 0 },
            ],
            1,
        );
        m.data.push(DataSegment {
            mode: DataMode::Passive,
            bytes: vec![1, 2, 3, 4],
        });
        cases.push(("trap_memory_init_after_drop", m));
    }
    // 8. Active data segment OOB at module init
    {
        let mut m = mem_trap(vec![], 1);
        m.data.push(DataSegment {
            mode: DataMode::Active {
                mem_idx: 0,
                offset: vec![Instr::I32Const(65534), Instr::End],
            },
            bytes: vec![1, 2, 3, 4],
        });
        cases.push(("trap_active_data_oob", m));
    }
    // 9. Active element segment OOB at module init
    {
        let mut m = make_module(
            vec![FuncType { params: vec![], results: vec![] }],
            vec![(0, vec![], vec![], Some("main"))],
        );
        m.tables.push(TableType {
            elem_type: RefType::FuncRef,
            limits: Limits { min: 1, max: Some(1) },
        });
        m.elements.push(ElemSegment {
            elem_type: RefType::FuncRef,
            mode: ElemMode::Active {
                table_idx: 0,
                offset: vec![Instr::I32Const(1), Instr::End],
            },
            items: ElemItems::FuncIndices(vec![0]),
        });
        cases.push(("trap_active_elem_oob", m));
    }
    // 10. call_indirect OOB table index
    {
        let mut m = build_call_indirect_module();
        let idx = m.functions.len() as u32;
        m.types.push(FuncType { params: vec![], results: vec![] });
        let t_void = (m.types.len() - 1) as u32;
        m.functions.push(t_void);
        m.codes.push(FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(1),
                Instr::I32Const(2),
                Instr::I32Const(99), // OOB
                Instr::CallIndirect { type_idx: 0, table_idx: 0 },
                Instr::Drop,
                Instr::End,
            ],
        });
        m.exports.push(Export { name: "main".into(), kind: ExportKind::Func, index: idx });
        cases.push(("trap_call_indirect_oob", m));
    }
    // 11. call_indirect uninitialized (null) slot 2
    {
        let mut m = build_call_indirect_module();
        let idx = m.functions.len() as u32;
        m.types.push(FuncType { params: vec![], results: vec![] });
        let t_void = (m.types.len() - 1) as u32;
        m.functions.push(t_void);
        m.codes.push(FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(1),
                Instr::I32Const(2),
                Instr::I32Const(2), // uninitialized null slot
                Instr::CallIndirect { type_idx: 0, table_idx: 0 },
                Instr::Drop,
                Instr::End,
            ],
        });
        m.exports.push(Export { name: "main".into(), kind: ExportKind::Func, index: idx });
        cases.push(("trap_call_indirect_null", m));
    }
    // 12. call_indirect signature mismatch (slot 5 has type (i32)->i32, called as (i32,i32)->i32)
    {
        let mut m = build_call_indirect_module();
        let idx = m.functions.len() as u32;
        m.types.push(FuncType { params: vec![], results: vec![] });
        let t_void = (m.types.len() - 1) as u32;
        m.functions.push(t_void);
        m.codes.push(FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(1),
                Instr::I32Const(2),
                Instr::I32Const(5), // dbl: (i32) -> i32
                Instr::CallIndirect { type_idx: 0, table_idx: 0 },
                Instr::Drop,
                Instr::End,
            ],
        });
        m.exports.push(Export { name: "main".into(), kind: ExportKind::Func, index: idx });
        cases.push(("trap_call_indirect_sig_mismatch", m));
    }

    cases
        .into_iter()
        .map(|(name, m)| {
            let prog = lower_to_program(&m).unwrap_or_else(|e| panic!("{name}: {e}"));
            scalar::check(&prog).unwrap_or_else(|e| panic!("{name}: scalar::check {e:?}"));
            (name, prog)
        })
        .collect()
}

fn bytecode_state_traps_in_eval() {
    for (name, prog) in build_state_trap_programs() {
        let outcome = scalar::run(&prog);
        assert_eq!(outcome.status, 1, "{name} should trap with status 1");
    }
}

fn bytecode_state_compiles_for_all_native_targets() {
    let targets = native_targets();
    assert!(!targets.is_empty(), "expected native targets");

    let (_, mem_mod) = lower_and_check(&build_memory_ops_module());
    let mem_prog = wrap_stateful_harness(
        &mem_mod,
        &[
            ("mem_size", vec![]),
            ("mem_grow", vec![ConstArg::I32(1)]),
            ("mem_fill", vec![ConstArg::I32(0), ConstArg::I32(7), ConstArg::I32(8)]),
            ("mem_copy", vec![ConstArg::I32(4), ConstArg::I32(0), ConstArg::I32(8)]),
        ],
    );

    let (_, ind_mod) = lower_and_check(&build_call_indirect_module());
    let ind_prog = wrap_stateful_harness(
        &ind_mod,
        &[("dispatch", vec![ConstArg::I32(0), ConstArg::I32(4), ConstArg::I32(5)])],
    );

    for target in targets {
        for prog in [&mem_prog, &ind_prog] {
            let exe = target.emit(prog);
            assert!(
                !exe.is_empty(),
                "target {} emitted empty executable",
                target.name()
            );
        }
    }
}

fn bytecode_state_native_execution_and_traps() {
    // 1. Linear memory loads/stores + unaligned + grow + copy + fill + data segments
    let (_, mem_mod) = lower_and_check(&build_memory_ops_module());
    let mem_prog = wrap_stateful_harness(
        &mem_mod,
        &[
            ("mem_size", vec![]),
            ("load_u8", vec![ConstArg::I32(16)]),
            ("mem_copy", vec![ConstArg::I32(18), ConstArg::I32(16), ConstArg::I32(4)]),
            ("load_u8", vec![ConstArg::I32(20)]),
            ("mem_grow", vec![ConstArg::I32(1)]),
            ("mem_size", vec![]),
            ("mem_grow", vec![ConstArg::I32(5)]),
        ],
    );
    let eval_mem = scalar::run(&mem_prog);
    assert_eq!(eval_mem.status, 0);
    let (native_mem_out, native_mem_status) = run_native_on_host(&mem_prog, "mem");
    assert_eq!(native_mem_status, 0);
    assert_eq!(native_mem_out, eval_mem.stdout);

    // 2. Globals + start + call_indirect
    let (_, ind_mod) = lower_and_check(&build_call_indirect_module());
    let ind_prog = wrap_stateful_harness(
        &ind_mod,
        &[
            ("tsize", vec![]),
            ("dispatch", vec![ConstArg::I32(0), ConstArg::I32(20), ConstArg::I32(5)]),
            ("dispatch", vec![ConstArg::I32(1), ConstArg::I32(20), ConstArg::I32(5)]),
            ("dispatch", vec![ConstArg::I32(3), ConstArg::I32(20), ConstArg::I32(5)]),
        ],
    );
    let eval_ind = scalar::run(&ind_prog);
    assert_eq!(eval_ind.status, 0);
    let (native_ind_out, native_ind_status) = run_native_on_host(&ind_prog, "ind");
    assert_eq!(native_ind_status, 0);
    assert_eq!(native_ind_out, eval_ind.stdout);

    // 3. Key trap cases exit with status 1 natively
    for (name, prog) in build_state_trap_programs() {
        if matches!(
            name,
            "trap_load_u32_wraparound"
                | "trap_memory_copy_oob"
                | "trap_call_indirect_null"
                | "trap_call_indirect_sig_mismatch"
        ) {
            let (_, status) = run_native_on_host(&prog, name);
            assert_eq!(status, 1, "native binary for {name} should exit with status 1");
        }
    }
}

fn bytecode_state_smith_round_trip() {
    // Real Smith program using strings, List, structs, closures, and loops,
    // with zero external host imports (<Alloc> only). Checks the exact
    // computed sum (1..=10 of i + 2*i = 3 * 55 = 165) and formatted string,
    // failing with an impossible allocation if either value disagrees.
    let make_source = |expected_total: u64, expected_label: &str| {
        format!(
            r#"
use std.int (wrapping_add)
use std.list (push, with_capacity)

struct Pair {{
  a: u64
  b: u64
}}

fn apply_pair(p: Pair, f: fn(u64, u64) -> u64) -> u64 {{
  f(p.a, p.b)
}}

fn main() <Alloc> {{
  mut nums: List[u64] = []
  loop i in 1..11 {{
    n: u64 = i
    p = Pair(a: n, b: wrapping_add(n, n))
    v = apply_pair(p, fn(x, y) {{ wrapping_add(x, y) }})
    push(mut nums, v)
  }}
  mut total: u64 = 0
  loop v in nums {{
    total = wrapping_add(total, v)
  }}
  label = "count={{RandomAccess.size(nums)}} total={{total}}"
  if total != {expected_total} or label != "{expected_label}" {{
    bad: List[u64] = with_capacity(1000000000000)
    _ = bad
  }}
}}
"#
        )
    };

    let host = Target::host().expect("expected supported host target");
    let bc_target = core_bytecode_target();

    // Passing case: exact computed sum (165) and label ("count=10 total=165")
    let source = make_source(165, "count=10 total=165");
    let direct_native =
        smith::compile(source.as_bytes(), host).expect("direct native compile failed");
    let (direct_out, direct_status) = run_native_bytes_on_host(&direct_native, "rt_direct");
    assert_eq!(direct_status, 0);

    let bc_bytes =
        smith::compile(source.as_bytes(), bc_target).expect("core bytecode compile failed");
    let decoded = bytecode_decode::decode_module(&bc_bytes).expect("decode Smith bytecode failed");
    assert!(
        decoded.imports.is_empty(),
        "pure <Alloc> Smith program should have 0 imports, got {:?}",
        decoded.imports
    );
    assert!(
        !decoded.memories.is_empty() && !decoded.globals.is_empty(),
        "Smith bytecode module should use linear memory and globals"
    );

    let lowered_prog = lower_to_program(&decoded).expect("lower Smith bytecode failed");
    scalar::check(&lowered_prog).expect("scalar::check on lowered Smith program failed");
    let optimized = scalar::passes(&lowered_prog);
    scalar::check(&optimized).expect("scalar::check after passes on lowered Smith program failed");

    let eval_out = scalar::run(&lowered_prog);
    assert_eq!(eval_out.status, 0);
    assert_eq!(eval_out.stdout, direct_out);

    let (rt_out, rt_status) = run_native_on_host(&lowered_prog, "rt_lowered");
    assert_eq!(rt_status, 0);
    assert_eq!(rt_out, direct_out);

    // Negative control: wrong expected label must trap (status 1) on both
    // direct native and lowered bytecode execution, proving the check runs.
    let bad_source = make_source(165, "count=10 total=999");
    let bad_bc =
        smith::compile(bad_source.as_bytes(), bc_target).expect("compile negative control failed");
    let bad_decoded =
        bytecode_decode::decode_module(&bad_bc).expect("decode negative control failed");
    let bad_prog = lower_to_program(&bad_decoded).expect("lower negative control failed");
    scalar::check(&bad_prog).expect("scalar::check on negative control failed");
    assert_eq!(
        scalar::run(&bad_prog).status,
        1,
        "mismatched computed label must trap in eval"
    );
    let (_, bad_rt_status) = run_native_on_host(&bad_prog, "rt_bad");
    assert_eq!(
        bad_rt_status, 1,
        "mismatched computed label must trap natively"
    );
}
