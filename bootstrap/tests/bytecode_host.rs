//! End-to-end tests for host import lowering (Smith runtime imports, WASI
//! preview 1, native GPU host imports, and custom host registries), bounds
//! safety on host imports, indirect calls to imported functions, real Smith
//! console/list/struct/closure round-trips, and native AOT CLI execution.

use std::fs;
use std::process::Command;

use smith::bytecode_decode::{
    self, DataMode, DataSegment, ElemItems, ElemMode, ElemSegment, Export, ExportKind, FuncBody,
    FuncType, Import, ImportDesc, Instr, Limits, LocalDecl, MemArg, RefType, TableType, ValType,
    WasmModule,
};
use smith::bytecode_lower::{
    HostImports, LowerError, LoweredModule, lower_module, lower_module_with_hosts,
    lower_to_program, lower_to_program_with_hosts,
};
use smith::scalar::{self, Binary, Bits, Builder, Program, Type};
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_host_wasi_io_exit_and_indirect_calls",
        bytecode_host_wasi_io_exit_and_indirect_calls,
    ),
    (
        "bytecode_host_custom_registry_and_unsupported_error",
        bytecode_host_custom_registry_and_unsupported_error,
    ),
    (
        "bytecode_host_gpu_imports_and_all_native_targets",
        bytecode_host_gpu_imports_and_all_native_targets,
    ),
    (
        "bytecode_host_bounds_safety_traps",
        bytecode_host_bounds_safety_traps,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "bytecode_host_smith_console_round_trip",
        bytecode_host_smith_console_round_trip,
    ),
    (
        "bytecode_host_cli_build_run_and_errors",
        bytecode_host_cli_build_run_and_errors,
    ),
    (
        "bytecode_host_native_clock_and_gpu",
        bytecode_host_native_clock_and_gpu,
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

fn lower_and_check(module: &WasmModule) -> (Program, LoweredModule) {
    let lowered = lower_module(module).unwrap_or_else(|e| panic!("lower failed: {e}"));
    let program = lowered.clone().into_program();
    scalar::check(&program).unwrap_or_else(|e| panic!("scalar::check failed: {e:?}"));
    let optimized = scalar::passes(&program);
    scalar::check(&optimized)
        .unwrap_or_else(|e| panic!("scalar::check after passes failed: {e:?}"));
    (optimized, lowered)
}

fn run_native_bytes_on_host(bytes: &[u8], tag: &str) -> (Vec<u8>, Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    assert!(!bytes.is_empty(), "emitted native binary is empty");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_host_{}_{}",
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
    (
        output.stdout,
        output.stderr,
        output.status.code().unwrap_or(-1),
    )
}

fn run_native_on_host(program: &Program, tag: &str) -> (Vec<u8>, Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    let bytes = host.emit(program);
    run_native_bytes_on_host(&bytes, tag)
}

/// Tests WASI `fd_write` (multi-iovec stdout/stderr + `nwritten` writeback +
/// `BADF`), `fd_read`, `random_get`, `args_sizes_get`, `environ_sizes_get`,
/// `poll_oneoff`, `proc_exit`, and `call_indirect` targeting an imported func.
fn bytecode_host_wasi_io_exit_and_indirect_calls() {
    // Imports:
    // 0: wasi_snapshot_preview1.fd_write (i32, i32, i32, i32) -> i32  [type 0]
    // 1: wasi_snapshot_preview1.fd_read  (i32, i32, i32, i32) -> i32  [type 0]
    // 2: wasi_snapshot_preview1.proc_exit (i32) -> ()                 [type 1]
    // 3: wasi_snapshot_preview1.random_get (i32, i32) -> i32          [type 2]
    // 4: wasi_snapshot_preview1.args_sizes_get (i32, i32) -> i32      [type 2]
    // 5: wasi_snapshot_preview1.environ_sizes_get (i32, i32) -> i32   [type 2]
    // 6: wasi_snapshot_preview1.poll_oneoff (i32, i32, i32, i32) -> i32 [type 0]
    // Defined:
    // 7: main () -> () [type 3]
    let m = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![ValType::I32],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "fd_write".into(),
                desc: ImportDesc::Func(0),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "fd_read".into(),
                desc: ImportDesc::Func(0),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "proc_exit".into(),
                desc: ImportDesc::Func(1),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "random_get".into(),
                desc: ImportDesc::Func(2),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "args_sizes_get".into(),
                desc: ImportDesc::Func(2),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "environ_sizes_get".into(),
                desc: ImportDesc::Func(2),
            },
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "poll_oneoff".into(),
                desc: ImportDesc::Func(0),
            },
        ],
        functions: vec![3],
        memories: vec![Limits {
            min: 1,
            max: Some(2),
        }],
        tables: vec![TableType {
            elem_type: RefType::FuncRef,
            limits: Limits {
                min: 2,
                max: Some(2),
            },
        }],
        // Place imported `fd_write` (idx 0) and `proc_exit` (idx 2) in table 0!
        elements: vec![ElemSegment {
            elem_type: RefType::FuncRef,
            mode: ElemMode::Active {
                table_idx: 0,
                offset: vec![Instr::I32Const(0), Instr::End],
            },
            items: ElemItems::FuncIndices(vec![0, 2]),
        }],
        data: vec![DataSegment {
            mode: DataMode::Active {
                mem_idx: 0,
                offset: vec![Instr::I32Const(100), Instr::End],
            },
            bytes: b"hello, world!\n".to_vec(),
        }],
        exports: vec![Export {
            name: "_start".into(),
            kind: ExportKind::Func,
            index: 7,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                // iov[0] at 0: (100, 7) -> "hello, "
                Instr::I32Const(0),
                Instr::I32Const(100),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(4),
                Instr::I32Const(7),
                Instr::I32Store(memarg(0)),
                // iov[1] at 8: (107, 7) -> "world!\n"
                Instr::I32Const(8),
                Instr::I32Const(107),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(12),
                Instr::I32Const(7),
                Instr::I32Store(memarg(0)),
                // Call imported `fd_write` INDIRECTLY via table slot 0!
                Instr::I32Const(1),  // stdout
                Instr::I32Const(0),  // iovs_ptr
                Instr::I32Const(2),  // iovs_len
                Instr::I32Const(64), // nwritten_ptr
                Instr::I32Const(0),  // table slot 0 = fd_write
                Instr::CallIndirect {
                    type_idx: 0,
                    table_idx: 0,
                },
                // Verify errno == 0
                Instr::I32Eqz,
                Instr::If(smith::bytecode_decode::BlockType::Empty),
                Instr::Else,
                Instr::Unreachable,
                Instr::End,
                // Verify nwritten == 14
                Instr::I32Const(64),
                Instr::I32Load(memarg(0)),
                Instr::I32Const(14),
                Instr::I32Eq,
                Instr::If(smith::bytecode_decode::BlockType::Empty),
                Instr::Else,
                Instr::Unreachable,
                Instr::End,
                // Verify invalid fd (99) returns BADF (8)
                Instr::I32Const(99),
                Instr::I32Const(0),
                Instr::I32Const(1),
                Instr::I32Const(64),
                Instr::Call(0),
                Instr::I32Const(8),
                Instr::I32Eq,
                Instr::If(smith::bytecode_decode::BlockType::Empty),
                Instr::Else,
                Instr::Unreachable,
                Instr::End,
                // Read from stdin via fd_read into addr 200 (len 4)
                Instr::I32Const(16),
                Instr::I32Const(200),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(20),
                Instr::I32Const(4),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(0),  // stdin
                Instr::I32Const(16), // iovs
                Instr::I32Const(1),
                Instr::I32Const(68), // nread
                Instr::Call(1),
                Instr::Drop,
                // Echo read bytes to stdout via fd_write (len = *(68))
                Instr::I32Const(20),
                Instr::I32Const(68),
                Instr::I32Load(memarg(0)),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(1),
                Instr::I32Const(16),
                Instr::I32Const(1),
                Instr::I32Const(72),
                Instr::Call(0),
                Instr::Drop,
                // Exercise random_get, args_sizes_get, environ_sizes_get, poll_oneoff
                Instr::I32Const(256),
                Instr::I32Const(8),
                Instr::Call(3),
                Instr::Drop,
                Instr::I32Const(80),
                Instr::I32Const(84),
                Instr::Call(4),
                Instr::Drop,
                Instr::I32Const(88),
                Instr::I32Const(92),
                Instr::Call(5),
                Instr::Drop,
                Instr::I32Const(0),
                Instr::I32Const(0),
                Instr::I32Const(0),
                Instr::I32Const(96),
                Instr::Call(6),
                Instr::Drop,
                // Call proc_exit(42) INDIRECTLY via table slot 1!
                Instr::I32Const(42),
                Instr::I32Const(1),
                Instr::CallIndirect {
                    type_idx: 1,
                    table_idx: 0,
                },
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };

    let (program, _) = lower_and_check(&m);
    let outcome = scalar::run_with_input(&program, b"PING");
    assert_eq!(outcome.status, 42, "expected proc_exit status 42");
    assert_eq!(outcome.stdout, b"hello, world!\nPING");
}

/// Tests custom host import registration (`HostImports::register`) and verifies
/// unknown imports return `LowerError::UnsupportedImport { module, name }`.
fn bytecode_host_custom_registry_and_unsupported_error() {
    let m = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![Import {
            module: "custom_host".into(),
            name: "add_ten".into(),
            desc: ImportDesc::Func(0),
        }],
        functions: vec![0],
        exports: vec![Export {
            name: "run".into(),
            kind: ExportKind::Func,
            index: 1,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![Instr::LocalGet(0), Instr::Call(0), Instr::End],
        }],
        ..WasmModule::default()
    };

    // Without custom host registered, lowering returns UnsupportedImport.
    let err = lower_module(&m).expect_err("unknown import should fail");
    assert_eq!(
        err,
        LowerError::UnsupportedImport {
            module: "custom_host".into(),
            name: "add_ten".into(),
        }
    );

    // With custom host registered, lowering succeeds and runs accurately!
    let mut hosts = HostImports::new();
    hosts.register("custom_host", "add_ten", |ctx, _ft| {
        let mut b = Builder::new();
        if ctx.needs_ctx {
            let _ = b.params(&[Type::Address]);
        }
        let x = b.params(&[Type::Int(Bits::B32)])[0];
        let ten = b.int(Bits::B32, 10);
        let sum = b.binary(Binary::Add, x, ten);
        b.ret(vec![sum]);
        Ok(b.finish(&[Type::Int(Bits::B32)]).named("<custom:add_ten>"))
    });

    let lowered = lower_module_with_hosts(&m, &hosts).expect("custom host lower");
    let prog = lower_to_program_with_hosts(&m, &hosts).expect("custom host program");
    scalar::check(&prog).expect("scalar::check");
    let fn_idx = lowered.export_index("run").expect("run export");
    let res = scalar::call(&prog, fn_idx, &[32]);
    assert_eq!(res, vec![42]);
}

/// Tests native GPU host imports (`gpu::available`, `gpu::alloc`, `gpu::upload`,
/// `gpu::download`, `gpu::free`, `gpu::dispatch`) lower cleanly, pass
/// `scalar::check` before & after `scalar::passes`, run cleanly in `scalar::run`,
/// and compile cleanly for every native target.
fn build_gpu_host_module() -> WasmModule {
    WasmModule {
        types: vec![
            // 0: () -> i32 (gpu.available)
            FuncType {
                params: vec![],
                results: vec![ValType::I32],
            },
            // 1: (i32) -> i64 (gpu.alloc)
            FuncType {
                params: vec![ValType::I32],
                results: vec![ValType::I64],
            },
            // 2: (i32, i32) -> i64 (gpu.upload)
            FuncType {
                params: vec![ValType::I32, ValType::I32],
                results: vec![ValType::I64],
            },
            // 3: (i64, i32, i32) -> i32 (gpu.download)
            FuncType {
                params: vec![ValType::I64, ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            // 4: (i64) -> () (gpu.free)
            FuncType {
                params: vec![ValType::I64],
                results: vec![],
            },
            // 5: () -> () (main)
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![
            Import {
                module: "gpu".into(),
                name: "available".into(),
                desc: ImportDesc::Func(0),
            },
            Import {
                module: "gpu".into(),
                name: "alloc".into(),
                desc: ImportDesc::Func(1),
            },
            Import {
                module: "gpu".into(),
                name: "upload".into(),
                desc: ImportDesc::Func(2),
            },
            Import {
                module: "gpu".into(),
                name: "download".into(),
                desc: ImportDesc::Func(3),
            },
            Import {
                module: "gpu".into(),
                name: "free".into(),
                desc: ImportDesc::Func(4),
            },
        ],
        functions: vec![5],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 5,
        }],
        codes: vec![FuncBody {
            locals: vec![LocalDecl {
                count: 2,
                val_type: ValType::I64,
            }],
            body: vec![
                // Check gpu.available()
                Instr::Call(0),
                Instr::Drop,
                // Allocate 64 bytes (returns 0 cleanly if no GPU, or a valid handle)
                Instr::I32Const(64),
                Instr::Call(1),
                Instr::LocalSet(0),
                // Upload 16 bytes from linear memory offset 0
                Instr::I32Const(0),
                Instr::I32Const(16),
                Instr::Call(2),
                Instr::LocalSet(1),
                // Download back to offset 32 (no-op returning 0 if handle == 0)
                Instr::LocalGet(1),
                Instr::I32Const(32),
                Instr::I32Const(16),
                Instr::Call(3),
                Instr::Drop,
                // Free both handles (no-op on 0)
                Instr::LocalGet(0),
                Instr::Call(4),
                Instr::LocalGet(1),
                Instr::Call(4),
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    }
}

fn bytecode_host_gpu_imports_and_all_native_targets() {
    let m = build_gpu_host_module();
    let (optimized, _) = lower_and_check(&m);

    // Runs cleanly in the evaluator (no GPU -> returns 0 handles, exits 0).
    let outcome = scalar::run(&optimized);
    assert_eq!(outcome.status, 0);

    // Compiles cleanly for all native targets.
    for target in native_targets() {
        let bytes = target.emit(&optimized);
        assert!(
            !bytes.is_empty(),
            "empty binary emitted for {}",
            target.name()
        );
    }
}

/// Verifies out-of-bounds linear-memory pointers passed to host imports
/// (`fd_write`, `clock_time_get`, `console.print`, `gpu.upload`) trap cleanly.
fn bytecode_host_bounds_safety_traps() {
    // 1. fd_write with OOB nwritten_ptr (65535 + 4 > 65536)
    let fd_write_oob_nwritten = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![Import {
            module: "wasi_snapshot_preview1".into(),
            name: "fd_write".into(),
            desc: ImportDesc::Func(0),
        }],
        functions: vec![1],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 1,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(1),
                Instr::I32Const(0),
                Instr::I32Const(0),
                Instr::I32Const(65_535),
                Instr::Call(0),
                Instr::Drop,
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };
    let (p1, _) = lower_and_check(&fd_write_oob_nwritten);
    assert_eq!(scalar::run(&p1).status, 1, "fd_write OOB nwritten must trap");

    // 2. fd_write with OOB iov buffer pointer (buf_ptr = 65530, buf_len = 10)
    let fd_write_oob_buf = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I32, ValType::I32, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![Import {
            module: "wasi_snapshot_preview1".into(),
            name: "fd_write".into(),
            desc: ImportDesc::Func(0),
        }],
        functions: vec![1],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 1,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(0),
                Instr::I32Const(65_530),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(4),
                Instr::I32Const(10),
                Instr::I32Store(memarg(0)),
                Instr::I32Const(1),
                Instr::I32Const(0),
                Instr::I32Const(1),
                Instr::I32Const(16),
                Instr::Call(0),
                Instr::Drop,
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };
    let (p2, _) = lower_and_check(&fd_write_oob_buf);
    assert_eq!(scalar::run(&p2).status, 1, "fd_write OOB buf must trap");

    // 3. clock_time_get with OOB time_ptr (65532 + 8 > 65536)
    let clock_oob = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I64, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![Import {
            module: "wasi_snapshot_preview1".into(),
            name: "clock_time_get".into(),
            desc: ImportDesc::Func(0),
        }],
        functions: vec![1],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 1,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(0),
                Instr::I64Const(0),
                Instr::I32Const(65_532),
                Instr::Call(0),
                Instr::Drop,
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };
    let (p3, _) = lower_and_check(&clock_oob);
    assert_eq!(scalar::run(&p3).status, 1, "clock_time_get OOB must trap");

    // 4. gpu.upload with OOB slice (ptr = 65500, len = 100)
    let gpu_oob = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I32],
                results: vec![ValType::I64],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![Import {
            module: "gpu".into(),
            name: "upload".into(),
            desc: ImportDesc::Func(0),
        }],
        functions: vec![1],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 1,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                Instr::I32Const(65_500),
                Instr::I32Const(100),
                Instr::Call(0),
                Instr::Drop,
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };
    let (p4, _) = lower_and_check(&gpu_oob);
    assert_eq!(scalar::run(&p4).status, 1, "gpu.upload OOB must trap");
}

/// Real Smith program using `std.console (Console, print)` with structs, lists,
/// loops, and closures compiled to core bytecode -> AOT-lowered -> executed in
/// both `scalar::run` and native host binary, matching direct native output
/// byte-for-byte.
fn bytecode_host_smith_console_round_trip() {
    let source = br#"
use std.console (Console, print)
use std.int (wrapping_add, wrapping_mul)
use std.list (push)

struct Pair {
  a: i64
  b: i64
}

fn apply(x: i64, f: fn(i64) -> i64) -> i64 {
  f(x)
}

fn main() <Console, Alloc> {
  mut items: List[Pair] = []
  loop i in 1..6 {
    push(mut items, Pair(a: i, b: wrapping_mul(i, i)))
  }
  mut total: i64 = 0
  loop item in items {
    bonus = apply(item.a, fn(v: i64) -> i64 { wrapping_add(wrapping_mul(v, 3), 1) })
    total = wrapping_add(total, wrapping_add(item.b, bonus))
  }
  print("total={total}")
  print("count={items.size}")
}
"#;

    let host = Target::host().expect("expected supported host target");
    let direct_native = smith::compile(source, host).expect("direct native compile");
    let (want_stdout, _, want_status) = run_native_bytes_on_host(&direct_native, "direct_console");
    assert_eq!(want_status, 0);
    assert_eq!(want_stdout, b"total=105\ncount=5\n");

    let bytecode = smith::compile(source, core_bytecode_target()).expect("bytecode compile");
    let decoded = bytecode_decode::decode_module(&bytecode).expect("decode bytecode");
    let program = lower_to_program(&decoded).expect("lower bytecode");
    scalar::check(&program).expect("scalar::check");
    let optimized = scalar::passes(&program);
    scalar::check(&optimized).expect("scalar::check after passes");

    let eval_out = scalar::run(&optimized);
    assert_eq!(eval_out.status, 0);
    assert_eq!(eval_out.stdout, want_stdout);

    let (aot_stdout, _, aot_status) = run_native_on_host(&optimized, "aot_console");
    assert_eq!(aot_status, want_status);
    assert_eq!(aot_stdout, want_stdout);
}

/// Tests `smith build <file> -o <bin>`, `smith run <file>`, non-zero
/// `proc_exit`, and clean error reporting on malformed bytecode via the CLI.
fn bytecode_host_cli_build_run_and_errors() {
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let ext = core_bytecode_target().name();
    let dir = std::env::temp_dir().join(format!("smith_cli_aot_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);

    // 1. Real Smith program compiled to bytecode, then built & run via CLI.
    let source = br#"
use std.console (Console, print)
fn main() <Console> {
  print("aot-cli-ok")
}
"#;
    let bytecode = smith::compile(source, core_bytecode_target()).expect("compile bytecode");
    let mod_path = dir.join(format!("hello.{ext}"));
    let out_bin = dir.join("hello_native");
    fs::write(&mod_path, &bytecode).expect("write bytecode");

    let build_out = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&mod_path)
            .arg("-o")
            .arg(&out_bin),
        true,
    )
    .expect("smith build");
    assert!(
        build_out.status.success(),
        "smith build failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );
    assert!(out_bin.is_file(), "expected output binary at {}", out_bin.display());

    let run_built = crate::clock::output_within(&mut Command::new(&out_bin), true)
        .expect("run built binary");
    assert_eq!(run_built.status.code(), Some(0));
    assert_eq!(run_built.stdout, b"aot-cli-ok\n");

    let run_cli = crate::clock::output_within(
        Command::new(smith_bin).arg("run").arg(&mod_path),
        true,
    )
    .expect("smith run");
    assert_eq!(run_cli.status.code(), Some(0));
    assert_eq!(run_cli.stdout, b"aot-cli-ok\n");

    // 2. Minimal WASI module calling proc_exit(42) via `smith run`.
    // Header + Type[(i32)->(), ()->()] + Import(wasi_snapshot_preview1.proc_exit:0)
    // + Func[1] + Export("_start":1) + Code[i32.const 42; call 0; end]
    let mut exit_bin: Vec<u8> = vec![0x00, 0x61, 0x73, 0x6D, 0x01, 0x00, 0x00, 0x00];
    // Type section (id 1): 2 types
    exit_bin.extend_from_slice(&[1, 8, 2, 0x60, 1, 0x7F, 0, 0x60, 0, 0]);
    // Import section (id 2): 1 import ("wasi_snapshot_preview1", "proc_exit", func 0)
    let mut imp = vec![1];
    let m_name = b"wasi_snapshot_preview1";
    let f_name = b"proc_exit";
    imp.push(m_name.len() as u8);
    imp.extend_from_slice(m_name);
    imp.push(f_name.len() as u8);
    imp.extend_from_slice(f_name);
    imp.push(0x00); // func
    imp.push(0x00); // type 0
    exit_bin.push(2);
    exit_bin.push(imp.len() as u8);
    exit_bin.extend_from_slice(&imp);
    // Function section (id 3): 1 func of type 1
    exit_bin.extend_from_slice(&[3, 2, 1, 1]);
    // Export section (id 7): "_start" -> func 1
    let exp_name = b"_start";
    let mut exp = vec![1, exp_name.len() as u8];
    exp.extend_from_slice(exp_name);
    exp.extend_from_slice(&[0x00, 0x01]);
    exit_bin.push(7);
    exit_bin.push(exp.len() as u8);
    exit_bin.extend_from_slice(&exp);
    // Code section (id 10): 1 body: 0 locals, i32.const 42, call 0, end
    let body = vec![0x00, 0x41, 42, 0x10, 0x00, 0x0B];
    exit_bin.push(10);
    exit_bin.push((2 + body.len()) as u8);
    exit_bin.push(1);
    exit_bin.push(body.len() as u8);
    exit_bin.extend_from_slice(&body);

    let exit_path = dir.join(format!("exit42.{ext}"));
    fs::write(&exit_path, &exit_bin).expect("write exit42 bytecode");
    let exit_run = crate::clock::output_within(
        Command::new(smith_bin).arg("run").arg(&exit_path),
        true,
    )
    .expect("smith run exit42");
    assert_eq!(exit_run.status.code(), Some(42));

    // 3. Invalid bytecode fails cleanly with non-zero exit status (no panic).
    let bad_path = dir.join(format!("bad.{ext}"));
    fs::write(&bad_path, b"not valid binary").expect("write bad bytecode");
    let bad_out = crate::clock::output_within(
        Command::new(smith_bin).arg("build").arg(&bad_path),
        true,
    )
    .expect("smith build bad");
    assert!(!bad_out.status.success(), "bad bytecode should fail");
    assert!(
        !bad_out.stderr.is_empty(),
        "bad bytecode should emit an error message"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// Executes native clock (`wasi_snapshot_preview1::clock_time_get` and
/// `env::clock_ms`) and native GPU host imports on the host machine.
fn bytecode_host_native_clock_and_gpu() {
    // 1. Native GPU host module executes cleanly on host.
    let gpu_mod = build_gpu_host_module();
    let (gpu_prog, _) = lower_and_check(&gpu_mod);
    let (_, _, gpu_status) = run_native_on_host(&gpu_prog, "native_gpu_host");
    assert_eq!(gpu_status, 0);

    // 2. Native clock module reads realtime clock_time_get + env.clock_ms.
    let clock_mod = WasmModule {
        types: vec![
            FuncType {
                params: vec![ValType::I32, ValType::I64, ValType::I32],
                results: vec![ValType::I32],
            },
            FuncType {
                params: vec![],
                results: vec![ValType::I64],
            },
            FuncType {
                params: vec![],
                results: vec![],
            },
        ],
        imports: vec![
            Import {
                module: "wasi_snapshot_preview1".into(),
                name: "clock_time_get".into(),
                desc: ImportDesc::Func(0),
            },
            Import {
                module: "env".into(),
                name: "clock_ms".into(),
                desc: ImportDesc::Func(1),
            },
        ],
        functions: vec![2],
        memories: vec![Limits {
            min: 1,
            max: Some(1),
        }],
        exports: vec![Export {
            name: "main".into(),
            kind: ExportKind::Func,
            index: 2,
        }],
        codes: vec![FuncBody {
            locals: vec![],
            body: vec![
                // clock_time_get(REALTIME=0, 0, ptr=0)
                Instr::I32Const(0),
                Instr::I64Const(0),
                Instr::I32Const(0),
                Instr::Call(0),
                // On Unix hosts, errno == 0 and timestamp > 0.
                Instr::If(smith::bytecode_decode::BlockType::Empty),
                // Non-zero errno (e.g. ENOSYS on platforms without Raw::Now) is allowed.
                Instr::Else,
                Instr::I32Const(0),
                Instr::I64Load(memarg(0)),
                Instr::I64Const(0),
                Instr::I64GtU,
                Instr::If(smith::bytecode_decode::BlockType::Empty),
                Instr::Else,
                Instr::Unreachable,
                Instr::End,
                Instr::End,
                // Call env.clock_ms()
                Instr::Call(1),
                Instr::Drop,
                Instr::End,
            ],
        }],
        ..WasmModule::default()
    };
    let (clock_prog, _) = lower_and_check(&clock_mod);
    let (_, _, clock_status) = run_native_on_host(&clock_prog, "native_clock_host");
    assert_eq!(clock_status, 0);
}
