//! End-to-end tests for embeddable bytecode AOT static library emission
//! (`--emit staticlib`: `lib<name>.a` + `<name>.h`), per-instance lifecycle,
//! concurrent multi-instance execution, and non-fatal in-process trap return.

use std::fs;
use std::process::Command;

use smith::bytecode_decode::{
    self, DataMode, DataSegment, ElemItems, ElemMode, ElemSegment, Export, ExportKind, FuncBody,
    FuncType, Global, GlobalType, Import, ImportDesc, Instr, Limits, MemArg, RefType, TableType,
    ValType, WasmModule,
};
use smith::bytecode_lower::{
    EmbedOptions, SMITH_AOT_ERR_OOM, SMITH_AOT_ERR_TRAP, SMITH_AOT_OK, lower_embeddable,
};
use smith::scalar;
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_embed_lowering_passes_and_header",
        bytecode_embed_lowering_passes_and_header,
    ),
    (
        "bytecode_embed_object_and_archive_formats",
        bytecode_embed_object_and_archive_formats,
    ),
    (
        "bytecode_embed_host_callbacks_lowering_and_formats",
        bytecode_embed_host_callbacks_lowering_and_formats,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "bytecode_embed_c_link_concurrent_and_traps",
        bytecode_embed_c_link_concurrent_and_traps,
    ),
    (
        "bytecode_embed_host_callbacks_c_link_and_isolation",
        bytecode_embed_host_callbacks_c_link_and_isolation,
    ),
    (
        "bytecode_embed_component_staticlib_c_link",
        bytecode_embed_component_staticlib_c_link,
    ),
    (
        "bytecode_embed_multi_instance_trap_propagation",
        bytecode_embed_multi_instance_trap_propagation,
    ),
];

fn memarg(offset: u32) -> MemArg {
    MemArg { align: 0, offset }
}

/// Builds a rich module covering arithmetic, mutable globals, linear memory +
/// active data segment, indirect calls (`call_indirect`), multi-value returns,
/// stack-spilled multi-argument calls, and every trap category (`unreachable`,
/// div-by-zero, `INT_MIN / -1`, OOB memory load, `call_indirect`
/// OOB/null/type-mismatch, and nested call trap propagation).
fn rich_embed_module() -> WasmModule {
    // Types:
    // 0: (i32, i32) -> i32
    // 1: (i32) -> i32
    // 2: () -> i32
    // 3: (i32, i32, i32, i32, i32, i32, i32, f64) -> i64
    // 4: (i32, i32) -> (i32, i64)
    let types = vec![
        FuncType {
            params: vec![ValType::I32, ValType::I32],
            results: vec![ValType::I32],
        },
        FuncType {
            params: vec![ValType::I32],
            results: vec![ValType::I32],
        },
        FuncType {
            params: vec![],
            results: vec![ValType::I32],
        },
        FuncType {
            params: vec![
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::F64,
            ],
            results: vec![ValType::I64],
        },
        FuncType {
            params: vec![ValType::I32, ValType::I32],
            results: vec![ValType::I32, ValType::I64],
        },
    ];

    // Functions:
    // 0 (type 0): add(a, b) -> a + b
    // 1 (type 1): double(x) -> x * 2
    // 2 (type 1): inc_global(delta) -> g0 += delta; return g0
    // 3 (type 0): mem_rw(addr, val) -> mem[addr] = val; return mem[addr]
    // 4 (type 1): read_byte(addr) -> i32.load8_u(addr)
    // 5 (type 0): call_table(idx, arg) -> call_indirect(type 1)(arg, idx)
    // 6 (type 2): trap_unreachable() -> unreachable
    // 7 (type 0): div_s(a, b) -> a / b
    // 8 (type 1): load_i32(addr) -> i32.load(addr)
    // 9 (type 2): trap_nested() -> call trap_unreachable() + 99
    // 10 (type 3): many_args(a0..a6, d) -> (a0+...+a6) + trunc_s(d)
    // 11 (type 4): multi_ret(a, b) -> (a + b, i64(a) * i64(b))
    let functions = vec![0, 1, 1, 0, 1, 0, 2, 0, 1, 2, 3, 4];

    let codes = vec![
        // 0: add
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::I32Add,
                Instr::End,
            ],
        },
        // 1: double
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::I32Const(2),
                Instr::I32Mul,
                Instr::End,
            ],
        },
        // 2: inc_global
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::GlobalGet(0),
                Instr::LocalGet(0),
                Instr::I32Add,
                Instr::GlobalSet(0),
                Instr::GlobalGet(0),
                Instr::End,
            ],
        },
        // 3: mem_rw
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::I32Store(memarg(0)),
                Instr::LocalGet(0),
                Instr::I32Load(memarg(0)),
                Instr::End,
            ],
        },
        // 4: read_byte
        FuncBody {
            locals: vec![],
            body: vec![Instr::LocalGet(0), Instr::I32Load8U(memarg(0)), Instr::End],
        },
        // 5: call_table(idx, arg) -> call_indirect type 1
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(1),
                Instr::LocalGet(0),
                Instr::CallIndirect {
                    type_idx: 1,
                    table_idx: 0,
                },
                Instr::End,
            ],
        },
        // 6: trap_unreachable
        FuncBody {
            locals: vec![],
            body: vec![Instr::Unreachable, Instr::End],
        },
        // 7: div_s
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::I32DivS,
                Instr::End,
            ],
        },
        // 8: load_i32
        FuncBody {
            locals: vec![],
            body: vec![Instr::LocalGet(0), Instr::I32Load(memarg(0)), Instr::End],
        },
        // 9: trap_nested
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::Call(6),
                Instr::I32Const(99),
                Instr::I32Add,
                Instr::End,
            ],
        },
        // 10: many_args
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::I32Add,
                Instr::LocalGet(2),
                Instr::I32Add,
                Instr::LocalGet(3),
                Instr::I32Add,
                Instr::LocalGet(4),
                Instr::I32Add,
                Instr::LocalGet(5),
                Instr::I32Add,
                Instr::LocalGet(6),
                Instr::I32Add,
                Instr::I64ExtendI32S,
                Instr::LocalGet(7),
                Instr::I64TruncF64S,
                Instr::I64Add,
                Instr::End,
            ],
        },
        // 11: multi_ret
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::I32Add,
                Instr::LocalGet(0),
                Instr::I64ExtendI32S,
                Instr::LocalGet(1),
                Instr::I64ExtendI32S,
                Instr::I64Mul,
                Instr::End,
            ],
        },
    ];

    let exports = vec![
        Export {
            name: "add".into(),
            kind: ExportKind::Func,
            index: 0,
        },
        Export {
            name: "inc_global".into(),
            kind: ExportKind::Func,
            index: 2,
        },
        Export {
            name: "mem_rw".into(),
            kind: ExportKind::Func,
            index: 3,
        },
        Export {
            name: "read_byte".into(),
            kind: ExportKind::Func,
            index: 4,
        },
        Export {
            name: "call_table".into(),
            kind: ExportKind::Func,
            index: 5,
        },
        Export {
            name: "trap_unreachable".into(),
            kind: ExportKind::Func,
            index: 6,
        },
        Export {
            name: "div_s".into(),
            kind: ExportKind::Func,
            index: 7,
        },
        Export {
            name: "load_i32".into(),
            kind: ExportKind::Func,
            index: 8,
        },
        Export {
            name: "trap_nested".into(),
            kind: ExportKind::Func,
            index: 9,
        },
        Export {
            name: "many_args".into(),
            kind: ExportKind::Func,
            index: 10,
        },
        Export {
            name: "multi_ret".into(),
            kind: ExportKind::Func,
            index: 11,
        },
    ];

    WasmModule {
        types,
        imports: vec![],
        functions,
        tables: vec![TableType {
            elem_type: RefType::FuncRef,
            limits: Limits { min: 3, max: Some(3) },
        }],
        memories: vec![Limits { min: 1, max: Some(2) }],
        globals: vec![Global {
            ty: GlobalType {
                val_type: ValType::I32,
                mutable: true,
            },
            init: vec![Instr::I32Const(10), Instr::End],
        }],
        exports,
        start: None,
        // Table slot 0 = double (type 1), slot 1 = add (type 0, mismatches type 1), slot 2 = null.
        elements: vec![ElemSegment {
            mode: ElemMode::Active {
                table_idx: 0,
                offset: vec![Instr::I32Const(0), Instr::End],
            },
            elem_type: RefType::FuncRef,
            items: ElemItems::FuncIndices(vec![1, 0]),
        }],
        codes,
        data: vec![DataSegment {
            mode: DataMode::Active {
                mem_idx: 0,
                offset: vec![Instr::I32Const(0), Instr::End],
            },
            bytes: b"HELLO".to_vec(),
        }],
        data_count: None,
        custom_sections: vec![],
    }
}

/// Minimal binary encoder for the rich test module so CLI `smith build --emit staticlib`
/// can be exercised end-to-end on a real binary file on disk.
fn encode_rich_module_bytes() -> Vec<u8> {
    fn leb_u32(out: &mut Vec<u8>, mut v: u32) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn leb_i32(out: &mut Vec<u8>, mut v: i32) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        leb_u32(out, payload.len() as u32);
        out.extend_from_slice(payload);
    }
    fn val_code(ty: ValType) -> u8 {
        match ty {
            ValType::I32 => 0x7f,
            ValType::I64 => 0x7e,
            ValType::F32 => 0x7d,
            ValType::F64 => 0x7c,
            ValType::FuncRef => 0x70,
            ValType::ExternRef => 0x6f,
        }
    }

    let m = rich_embed_module();
    let mut out = vec![0x00, b'a', b's', b'm', 0x01, 0x00, 0x00, 0x00];

    // Section 1: Type
    let mut sec = Vec::new();
    leb_u32(&mut sec, m.types.len() as u32);
    for ft in &m.types {
        sec.push(0x60);
        leb_u32(&mut sec, ft.params.len() as u32);
        for &p in &ft.params {
            sec.push(val_code(p));
        }
        leb_u32(&mut sec, ft.results.len() as u32);
        for &r in &ft.results {
            sec.push(val_code(r));
        }
    }
    section(&mut out, 1, &sec);

    // Section 3: Function
    sec.clear();
    leb_u32(&mut sec, m.functions.len() as u32);
    for &tidx in &m.functions {
        leb_u32(&mut sec, tidx);
    }
    section(&mut out, 3, &sec);

    // Section 4: Table
    sec.clear();
    leb_u32(&mut sec, 1);
    sec.push(0x70); // funcref
    sec.push(0x01); // has max
    leb_u32(&mut sec, 3);
    leb_u32(&mut sec, 3);
    section(&mut out, 4, &sec);

    // Section 5: Memory
    sec.clear();
    leb_u32(&mut sec, 1);
    sec.push(0x01); // has max
    leb_u32(&mut sec, 1);
    leb_u32(&mut sec, 2);
    section(&mut out, 5, &sec);

    // Section 6: Global
    sec.clear();
    leb_u32(&mut sec, 1);
    sec.push(0x7f); // i32
    sec.push(0x01); // mut
    sec.push(0x41);
    leb_i32(&mut sec, 10);
    sec.push(0x0b);
    section(&mut out, 6, &sec);

    // Section 7: Export
    sec.clear();
    leb_u32(&mut sec, m.exports.len() as u32);
    for e in &m.exports {
        leb_u32(&mut sec, e.name.len() as u32);
        sec.extend_from_slice(e.name.as_bytes());
        sec.push(0x00); // func
        leb_u32(&mut sec, e.index);
    }
    section(&mut out, 7, &sec);

    // Section 9: Element
    sec.clear();
    leb_u32(&mut sec, 1);
    leb_u32(&mut sec, 0); // active table 0
    sec.push(0x41);
    leb_i32(&mut sec, 0);
    sec.push(0x0b);
    leb_u32(&mut sec, 2);
    leb_u32(&mut sec, 1); // double
    leb_u32(&mut sec, 0); // add
    section(&mut out, 9, &sec);

    // Section 10: Code
    sec.clear();
    leb_u32(&mut sec, m.codes.len() as u32);
    for body in &m.codes {
        let mut b = Vec::new();
        leb_u32(&mut b, 0); // 0 local decls
        for instr in &body.body {
            match instr {
                Instr::Unreachable => b.push(0x00),
                Instr::End => b.push(0x0b),
                Instr::Call(idx) => {
                    b.push(0x10);
                    leb_u32(&mut b, *idx);
                }
                Instr::CallIndirect {
                    type_idx,
                    table_idx,
                } => {
                    b.push(0x11);
                    leb_u32(&mut b, *type_idx);
                    leb_u32(&mut b, *table_idx);
                }
                Instr::LocalGet(idx) => {
                    b.push(0x20);
                    leb_u32(&mut b, *idx);
                }
                Instr::GlobalGet(idx) => {
                    b.push(0x23);
                    leb_u32(&mut b, *idx);
                }
                Instr::GlobalSet(idx) => {
                    b.push(0x24);
                    leb_u32(&mut b, *idx);
                }
                Instr::I32Load(ma) => {
                    b.push(0x28);
                    leb_u32(&mut b, ma.align);
                    leb_u32(&mut b, ma.offset);
                }
                Instr::I32Load8U(ma) => {
                    b.push(0x2d);
                    leb_u32(&mut b, ma.align);
                    leb_u32(&mut b, ma.offset);
                }
                Instr::I32Store(ma) => {
                    b.push(0x36);
                    leb_u32(&mut b, ma.align);
                    leb_u32(&mut b, ma.offset);
                }
                Instr::I32Const(n) => {
                    b.push(0x41);
                    leb_i32(&mut b, *n);
                }
                Instr::I32Add => b.push(0x6a),
                Instr::I32Mul => b.push(0x6c),
                Instr::I32DivS => b.push(0x6d),
                Instr::I64Add => b.push(0x7c),
                Instr::I64Mul => b.push(0x7e),
                Instr::I64ExtendI32S => b.push(0xac),
                Instr::I64TruncF64S => b.push(0xb0),
                other => panic!("unexpected test instr {other:?}"),
            }
        }
        leb_u32(&mut sec, b.len() as u32);
        sec.extend_from_slice(&b);
    }
    section(&mut out, 10, &sec);

    // Section 11: Data
    sec.clear();
    leb_u32(&mut sec, 1);
    leb_u32(&mut sec, 0); // active mem 0
    sec.push(0x41);
    leb_i32(&mut sec, 0);
    sec.push(0x0b);
    leb_u32(&mut sec, 5);
    sec.extend_from_slice(b"HELLO");
    section(&mut out, 11, &sec);

    // Sanity check round-trip through decoder + validator.
    let decoded = bytecode_decode::decode_module(&out).expect("decode test module");
    bytecode_decode::validate_module(&decoded).expect("validate test module");
    out
}

fn bytecode_embed_lowering_passes_and_header() {
    let module = rich_embed_module();
    let embed = lower_embeddable(
        &module,
        &EmbedOptions {
            prefix: "my-plugin".into(),
        },
    )
    .expect("lower_embeddable");

    assert_eq!(embed.prefix, "my_plugin");
    scalar::check(&embed.program).expect("scalar::check raw embed program");

    let opt = embed.optimize();
    scalar::check(&opt).expect("scalar::check optimized embed program");

    let generic_opt = scalar::passes(&embed.program);
    scalar::check(&generic_opt).expect("scalar::check generic passes");

    let header = embed.c_header();
    assert!(header.contains("#pragma once"));
    assert!(header.contains(&format!("#define SMITH_AOT_OK {SMITH_AOT_OK}")));
    assert!(header.contains(&format!("#define SMITH_AOT_ERR_TRAP {SMITH_AOT_ERR_TRAP}")));
    assert!(header.contains(&format!("#define SMITH_AOT_ERR_OOM {SMITH_AOT_ERR_OOM}")));
    assert!(header.contains("typedef struct my_plugin_instance my_plugin_instance;"));
    assert!(header.contains("my_plugin_instance* my_plugin_new(void);"));
    assert!(header.contains("void my_plugin_free(my_plugin_instance* inst);"));
    assert!(header.contains("int32_t my_plugin_last_error(const my_plugin_instance* inst);"));
    assert!(header.contains(
        "int32_t my_plugin_call_add(my_plugin_instance* inst, int32_t p0, int32_t p1, int32_t* out_0);"
    ));
    assert!(header.contains(
        "int32_t my_plugin_call_multi_ret(my_plugin_instance* inst, int32_t p0, int32_t p1, int32_t* out_0, int64_t* out_1);"
    ));
}

fn bytecode_embed_object_and_archive_formats() {
    let module = rich_embed_module();
    let embed = lower_embeddable(
        &module,
        &EmbedOptions {
            prefix: "plugin".into(),
        },
    )
    .expect("lower_embeddable");
    let optimized = embed.optimize();
    let exports = embed.exported_symbols();

    let staticlib_targets: Vec<Target> = Target::ALL
        .iter()
        .copied()
        .filter(|t| t.supports_staticlib())
        .collect();
    assert_eq!(staticlib_targets.len(), 4, "expected 4 staticlib targets");

    for target in staticlib_targets {
        let obj = target
            .emit_object(&optimized, &exports)
            .expect("emit_object");
        let is_elf = obj.starts_with(b"\x7fELF");
        let is_macho = obj.starts_with(&0xfeed_facfu32.to_le_bytes());
        assert!(is_elf || is_macho, "unexpected object format for {target:?}");
        if is_elf {
            let e_type = u16::from_le_bytes([obj[16], obj[17]]);
            assert_eq!(e_type, 1, "expected ET_REL for {target:?}");
        } else {
            let filetype = u32::from_le_bytes([obj[12], obj[13], obj[14], obj[15]]);
            assert_eq!(filetype, 1, "expected MH_OBJECT for {target:?}");
        }

        let archive = target
            .emit_staticlib("plugin.o", &optimized, &exports)
            .expect("emit_staticlib");
        assert!(
            archive.starts_with(b"!<arch>\n"),
            "missing archive magic for {target:?}"
        );
        if is_elf {
            assert_eq!(&archive[8..24], b"/               ");
        } else {
            assert_eq!(&archive[8..24], b"#1/16           ");
            assert_eq!(&archive[68..84], b"__.SYMDEF SORTED");
        }
        // Every exported symbol name must appear in the archive symbol table.
        for (sym, _) in &exports {
            let needle = if is_macho {
                format!("_{sym}\0")
            } else {
                format!("{sym}\0")
            };
            assert!(
                archive.windows(needle.len()).any(|w| w == needle.as_bytes()),
                "archive missing symbol `{sym}` for {target:?}"
            );
        }
    }
}

fn bytecode_embed_c_link_concurrent_and_traps() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    let dir = std::env::temp_dir().join(format!("smith_bytecode_embed_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let mod_path = dir.join(format!("plugin.{}sm", "wa"));
    fs::write(&mod_path, encode_rich_module_bytes()).expect("write bytecode module");

    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let build_out = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&mod_path)
            .arg("--emit")
            .arg("staticlib")
            .arg("-o")
            .arg(&dir),
        true,
    )
    .expect("run smith build --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libplugin.a");
    let header_path = dir.join("plugin.h");
    assert!(archive_path.is_file(), "libplugin.a was not created");
    assert!(header_path.is_file(), "plugin.h was not created");

    // Verify invalid CLI flags produce clean errors.
    let bad_emit = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&mod_path)
            .arg("--emit")
            .arg("unknown"),
        true,
    )
    .expect("run bad --emit");
    assert!(!bad_emit.status.success());

    let driver_c = r#"
#include "plugin.h"
#include <limits.h>
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

typedef struct {
    int id;
    int failed;
} worker_arg;

static void* worker_main(void* raw) {
    worker_arg* arg = (worker_arg*)raw;
    plugin_instance* inst = plugin_new();
    if (!inst) { arg->failed = 1; return NULL; }

    int32_t out = 0;
    for (int i = 1; i <= 50; i++) {
        if (plugin_call_inc_global(inst, arg->id, &out) != SMITH_AOT_OK) {
            arg->failed = 2;
            plugin_free(inst);
            return NULL;
        }
        int32_t expected = 10 + i * arg->id;
        if (out != expected) {
            arg->failed = 3;
            plugin_free(inst);
            return NULL;
        }
        int32_t mem_out = 0;
        int32_t addr = 64 + (i % 16) * 4;
        int32_t val = arg->id * 1000 + i;
        if (plugin_call_mem_rw(inst, addr, val, &mem_out) != SMITH_AOT_OK || mem_out != val) {
            arg->failed = 4;
            plugin_free(inst);
            return NULL;
        }
    }
    // Trigger an in-process trap in this thread and verify recovery.
    if (plugin_call_div_s(inst, 10, 0, &out) != SMITH_AOT_ERR_TRAP) {
        arg->failed = 5;
        plugin_free(inst);
        return NULL;
    }
    if (plugin_call_add(inst, arg->id, 7, &out) != SMITH_AOT_OK || out != arg->id + 7) {
        arg->failed = 6;
        plugin_free(inst);
        return NULL;
    }
    plugin_free(inst);
    return NULL;
}

int main(void) {
    plugin_instance* inst = plugin_new();
    CHECK(inst != NULL, "plugin_new returned NULL");
    CHECK(plugin_last_error(inst) == SMITH_AOT_OK, "initial last_error != OK");

    int32_t r32 = 0;
    int64_t r64 = 0;

    // 1. Normal calls & active data segment.
    CHECK(plugin_call_add(inst, 19, 23, &r32) == SMITH_AOT_OK && r32 == 42, "add");
    CHECK(plugin_call_add(inst, 1, 2, NULL) == SMITH_AOT_OK, "null out pointer");
    CHECK(plugin_call_read_byte(inst, 0, &r32) == SMITH_AOT_OK && r32 == 'H', "active data[0]");
    CHECK(plugin_call_read_byte(inst, 4, &r32) == SMITH_AOT_OK && r32 == 'O', "active data[4]");
    CHECK(plugin_call_inc_global(inst, 5, &r32) == SMITH_AOT_OK && r32 == 15, "inc_global 1");
    CHECK(plugin_call_inc_global(inst, 7, &r32) == SMITH_AOT_OK && r32 == 22, "inc_global 2");
    CHECK(plugin_call_mem_rw(inst, 100, 0x1234567, &r32) == SMITH_AOT_OK && r32 == 0x1234567, "mem_rw");
    CHECK(plugin_call_call_table(inst, 0, 21, &r32) == SMITH_AOT_OK && r32 == 42, "call_table valid");
    CHECK(plugin_call_many_args(inst, 1, 2, 3, 4, 5, 6, 7, 100.5, &r64) == SMITH_AOT_OK && r64 == 128, "many_args");
    CHECK(plugin_call_multi_ret(inst, 6, 7, &r32, &r64) == SMITH_AOT_OK && r32 == 13 && r64 == 42, "multi_ret");

    // 2. Non-fatal traps: unreachable, div-by-zero, INT_MIN / -1, OOB load,
    //    call_indirect OOB/null/signature-mismatch, and nested call propagation.
    CHECK(plugin_call_trap_unreachable(inst, &r32) == SMITH_AOT_ERR_TRAP, "trap_unreachable");
    CHECK(plugin_last_error(inst) == SMITH_AOT_ERR_TRAP, "last_error after unreachable");

    CHECK(plugin_call_div_s(inst, 42, 0, &r32) == SMITH_AOT_ERR_TRAP, "div_by_zero");
    CHECK(plugin_call_div_s(inst, INT32_MIN, -1, &r32) == SMITH_AOT_ERR_TRAP, "INT_MIN / -1");
    CHECK(plugin_call_load_i32(inst, 65536, &r32) == SMITH_AOT_ERR_TRAP, "oob load");
    CHECK(plugin_call_call_table(inst, 99, 1, &r32) == SMITH_AOT_ERR_TRAP, "call_indirect oob");
    CHECK(plugin_call_call_table(inst, 2, 1, &r32) == SMITH_AOT_ERR_TRAP, "call_indirect null");
    CHECK(plugin_call_call_table(inst, 1, 1, &r32) == SMITH_AOT_ERR_TRAP, "call_indirect type mismatch");
    CHECK(plugin_call_trap_nested(inst, &r32) == SMITH_AOT_ERR_TRAP, "nested call trap");

    // 3. Clean recovery on the same instance after traps.
    CHECK(plugin_call_add(inst, 100, 23, &r32) == SMITH_AOT_OK && r32 == 123, "recover after traps");
    CHECK(plugin_last_error(inst) == SMITH_AOT_OK, "last_error cleared after ok call");
    plugin_free(inst);
    plugin_free(NULL);

    // 4. Concurrent multi-instance execution on 8 pthreads.
    pthread_t threads[8];
    worker_arg args[8];
    for (int i = 0; i < 8; i++) {
        args[i].id = i + 1;
        args[i].failed = 0;
        CHECK(pthread_create(&threads[i], NULL, worker_main, &args[i]) == 0, "pthread_create");
    }
    for (int i = 0; i < 8; i++) {
        CHECK(pthread_join(threads[i], NULL) == 0, "pthread_join");
        CHECK(args[i].failed == 0, "worker thread failed");
    }

    printf("ALL_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write driver.c");

    let cc_out = crate::clock::output_within(
        Command::new("cc")
            .arg("-O2")
            .arg("-pthread")
            .arg("-I")
            .arg(&dir)
            .arg(&driver_path)
            .arg(&archive_path)
            .arg("-o")
            .arg(&exe_path),
        true,
    )
    .expect("compile C driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_out.stdout).trim(), "ALL_OK");
}

/// Builds a core module importing 6 diverse host functions:
/// - `env.add_scaled(i32, f64) -> i64` (mixed int + float + user_ctx)
/// - `smith:plugin/mem.sum_bytes(i32, i32) -> i32` (linear memory reader)
/// - `env.divmod(i32, i32) -> (i32, i32)` (multi-result callback)
/// - `env.many_host_args(i32 x 6, f64) -> i64` (C-ABI stack-spilled args)
/// - `env.maybe_fail(i32) -> i32` (host callback returning non-zero error)
/// - `env.optional_cb(i32) -> i32` (left NULL to test clean trap)
fn host_callback_module() -> WasmModule {
    let types = vec![
        // 0: (i32, f64) -> i64
        FuncType {
            params: vec![ValType::I32, ValType::F64],
            results: vec![ValType::I64],
        },
        // 1: (i32, i32) -> i32
        FuncType {
            params: vec![ValType::I32, ValType::I32],
            results: vec![ValType::I32],
        },
        // 2: (i32, i32) -> (i32, i32)
        FuncType {
            params: vec![ValType::I32, ValType::I32],
            results: vec![ValType::I32, ValType::I32],
        },
        // 3: (i32, i32, i32, i32, i32, i32, f64) -> i64
        FuncType {
            params: vec![
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::I32,
                ValType::F64,
            ],
            results: vec![ValType::I64],
        },
        // 4: (i32) -> i32
        FuncType {
            params: vec![ValType::I32],
            results: vec![ValType::I32],
        },
    ];

    let imports = vec![
        Import {
            module: "env".into(),
            name: "add_scaled".into(),
            desc: ImportDesc::Func(0),
        },
        Import {
            module: "smith:plugin/mem".into(),
            name: "sum_bytes".into(),
            desc: ImportDesc::Func(1),
        },
        Import {
            module: "env".into(),
            name: "divmod".into(),
            desc: ImportDesc::Func(2),
        },
        Import {
            module: "env".into(),
            name: "many_host_args".into(),
            desc: ImportDesc::Func(3),
        },
        Import {
            module: "env".into(),
            name: "maybe_fail".into(),
            desc: ImportDesc::Func(4),
        },
        Import {
            module: "env".into(),
            name: "optional_cb".into(),
            desc: ImportDesc::Func(4),
        },
    ];

    // Defined functions (indices 6..12):
    // 6 (type 0): run_add_scaled(x, d) -> call 0(x, d) + 1
    // 7 (type 1): run_sum_bytes(ptr, len) -> call 1(ptr, len)
    // 8 (type 2): run_divmod(a, b) -> call 2(a, b)
    // 9 (type 3): run_many(a0..a5, d) -> call 3(a0..a5, d)
    // 10 (type 4): run_maybe_fail(x) -> call 4(x) + 100
    // 11 (type 4): run_optional(x) -> call 5(x)
    let functions = vec![0, 1, 2, 3, 4, 4];
    let codes = vec![
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::Call(0),
                Instr::I64Const(1),
                Instr::I64Add,
                Instr::End,
            ],
        },
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::Call(1),
                Instr::End,
            ],
        },
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::Call(2),
                Instr::End,
            ],
        },
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::LocalGet(1),
                Instr::LocalGet(2),
                Instr::LocalGet(3),
                Instr::LocalGet(4),
                Instr::LocalGet(5),
                Instr::LocalGet(6),
                Instr::Call(3),
                Instr::End,
            ],
        },
        FuncBody {
            locals: vec![],
            body: vec![
                Instr::LocalGet(0),
                Instr::Call(4),
                Instr::I32Const(100),
                Instr::I32Add,
                Instr::End,
            ],
        },
        FuncBody {
            locals: vec![],
            body: vec![Instr::LocalGet(0), Instr::Call(5), Instr::End],
        },
    ];

    let exports = vec![
        Export {
            name: "run_add_scaled".into(),
            kind: ExportKind::Func,
            index: 6,
        },
        Export {
            name: "run_sum_bytes".into(),
            kind: ExportKind::Func,
            index: 7,
        },
        Export {
            name: "run_divmod".into(),
            kind: ExportKind::Func,
            index: 8,
        },
        Export {
            name: "run_many".into(),
            kind: ExportKind::Func,
            index: 9,
        },
        Export {
            name: "run_maybe_fail".into(),
            kind: ExportKind::Func,
            index: 10,
        },
        Export {
            name: "run_optional".into(),
            kind: ExportKind::Func,
            index: 11,
        },
    ];

    WasmModule {
        types,
        imports,
        functions,
        tables: vec![],
        memories: vec![Limits { min: 1, max: Some(2) }],
        globals: vec![],
        exports,
        start: None,
        elements: vec![],
        codes,
        data: vec![DataSegment {
            mode: DataMode::Active {
                mem_idx: 0,
                offset: vec![Instr::I32Const(16), Instr::End],
            },
            bytes: b"HELLO".to_vec(),
        }],
        data_count: None,
        custom_sections: vec![],
    }
}

fn encode_host_callback_module_bytes() -> Vec<u8> {
    fn leb_u32(out: &mut Vec<u8>, mut v: u32) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn leb_i32(out: &mut Vec<u8>, mut v: i32) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn leb_i64(out: &mut Vec<u8>, mut v: i64) {
        loop {
            let b = (v & 0x7f) as u8;
            v >>= 7;
            let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
            out.push(if done { b } else { b | 0x80 });
            if done {
                break;
            }
        }
    }
    fn section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        leb_u32(out, payload.len() as u32);
        out.extend_from_slice(payload);
    }
    fn val_code(ty: ValType) -> u8 {
        match ty {
            ValType::I32 => 0x7f,
            ValType::I64 => 0x7e,
            ValType::F32 => 0x7d,
            ValType::F64 => 0x7c,
            ValType::FuncRef => 0x70,
            ValType::ExternRef => 0x6f,
        }
    }

    let m = host_callback_module();
    let mut out = vec![0x00, b'a', b's', b'm', 0x01, 0x00, 0x00, 0x00];

    // Section 1: Type
    let mut sec = Vec::new();
    leb_u32(&mut sec, m.types.len() as u32);
    for ft in &m.types {
        sec.push(0x60);
        leb_u32(&mut sec, ft.params.len() as u32);
        for &p in &ft.params {
            sec.push(val_code(p));
        }
        leb_u32(&mut sec, ft.results.len() as u32);
        for &r in &ft.results {
            sec.push(val_code(r));
        }
    }
    section(&mut out, 1, &sec);

    // Section 2: Import
    sec.clear();
    leb_u32(&mut sec, m.imports.len() as u32);
    for imp in &m.imports {
        leb_u32(&mut sec, imp.module.len() as u32);
        sec.extend_from_slice(imp.module.as_bytes());
        leb_u32(&mut sec, imp.name.len() as u32);
        sec.extend_from_slice(imp.name.as_bytes());
        let ImportDesc::Func(tidx) = imp.desc else {
            unreachable!()
        };
        sec.push(0x00);
        leb_u32(&mut sec, tidx);
    }
    section(&mut out, 2, &sec);

    // Section 3: Function
    sec.clear();
    leb_u32(&mut sec, m.functions.len() as u32);
    for &tidx in &m.functions {
        leb_u32(&mut sec, tidx);
    }
    section(&mut out, 3, &sec);

    // Section 5: Memory
    sec.clear();
    leb_u32(&mut sec, 1);
    sec.push(0x01);
    leb_u32(&mut sec, 1);
    leb_u32(&mut sec, 2);
    section(&mut out, 5, &sec);

    // Section 7: Export
    sec.clear();
    leb_u32(&mut sec, m.exports.len() as u32);
    for e in &m.exports {
        leb_u32(&mut sec, e.name.len() as u32);
        sec.extend_from_slice(e.name.as_bytes());
        sec.push(0x00);
        leb_u32(&mut sec, e.index);
    }
    section(&mut out, 7, &sec);

    // Section 10: Code
    sec.clear();
    leb_u32(&mut sec, m.codes.len() as u32);
    for body in &m.codes {
        let mut b = Vec::new();
        leb_u32(&mut b, 0);
        for instr in &body.body {
            match instr {
                Instr::End => b.push(0x0b),
                Instr::Call(idx) => {
                    b.push(0x10);
                    leb_u32(&mut b, *idx);
                }
                Instr::LocalGet(idx) => {
                    b.push(0x20);
                    leb_u32(&mut b, *idx);
                }
                Instr::I32Const(n) => {
                    b.push(0x41);
                    leb_i32(&mut b, *n);
                }
                Instr::I64Const(n) => {
                    b.push(0x42);
                    leb_i64(&mut b, *n);
                }
                Instr::I32Add => b.push(0x6a),
                Instr::I64Add => b.push(0x7c),
                other => panic!("unexpected test instr {other:?}"),
            }
        }
        leb_u32(&mut sec, b.len() as u32);
        sec.extend_from_slice(&b);
    }
    section(&mut out, 10, &sec);

    // Section 11: Data
    sec.clear();
    leb_u32(&mut sec, 1);
    leb_u32(&mut sec, 0);
    sec.push(0x41);
    leb_i32(&mut sec, 16);
    sec.push(0x0b);
    leb_u32(&mut sec, 5);
    sec.extend_from_slice(b"HELLO");
    section(&mut out, 11, &sec);

    let decoded = bytecode_decode::decode_module(&out).expect("decode host callback module");
    bytecode_decode::validate_module(&decoded).expect("validate host callback module");
    out
}

fn bytecode_embed_host_callbacks_lowering_and_formats() {
    let module = host_callback_module();
    let embed = lower_embeddable(
        &module,
        &EmbedOptions {
            prefix: "host-mod".into(),
        },
    )
    .expect("lower_embeddable with host callbacks");

    assert_eq!(embed.prefix, "host_mod");
    assert_eq!(embed.imports.len(), 6);
    scalar::check(&embed.program).expect("scalar::check raw host callback program");

    let optimized = embed.optimize();
    scalar::check(&optimized).expect("scalar::check optimized host callback program");

    let header = embed.c_header();
    assert!(header.contains("typedef struct host_mod_hosts {"));
    assert!(header.contains(
        "int32_t (*env_add_scaled)(void* user_ctx, host_mod_instance* inst, int32_t p0, double p1, int64_t* out_0);"
    ));
    assert!(header.contains(
        "int32_t (*smith_plugin_mem_sum_bytes)(void* user_ctx, host_mod_instance* inst, int32_t p0, int32_t p1, int32_t* out_0);"
    ));
    assert!(header.contains(
        "int32_t (*env_divmod)(void* user_ctx, host_mod_instance* inst, int32_t p0, int32_t p1, int32_t* out_0, int32_t* out_1);"
    ));
    assert!(header.contains(
        "host_mod_instance* host_mod_new_with_hosts(const host_mod_hosts* hosts, void* user_ctx);"
    ));
    assert!(header.contains("void host_mod_set_user_ctx(host_mod_instance* inst, void* user_ctx);"));
    assert!(header.contains("void* host_mod_get_user_ctx(const host_mod_instance* inst);"));
    assert!(header.contains("uint8_t* host_mod_memory_data(host_mod_instance* inst);"));
    assert!(header.contains("size_t host_mod_memory_len(const host_mod_instance* inst);"));

    let exports = embed.exported_symbols();
    for target in Target::ALL.iter().copied().filter(|t| t.supports_staticlib()) {
        let archive = target
            .emit_staticlib("host_mod.o", &optimized, &exports)
            .expect("emit_staticlib with host callbacks");
        assert!(archive.starts_with(b"!<arch>\n"));
    }
}

fn bytecode_embed_host_callbacks_c_link_and_isolation() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_hosts_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let mod_path = dir.join(format!("hostmod.{}sm", "wa"));
    fs::write(&mod_path, encode_host_callback_module_bytes()).expect("write host callback module");

    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let build_out = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&mod_path)
            .arg("--emit")
            .arg("staticlib")
            .arg("-o")
            .arg(&dir),
        true,
    )
    .expect("run smith build --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libhostmod.a");
    let header_path = dir.join("hostmod.h");
    assert!(archive_path.is_file());
    assert!(header_path.is_file());

    let driver_c = r#"
#include "hostmod.h"
#include <pthread.h>
#include <stdio.h>
#include <stdlib.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

typedef struct {
    int64_t household_id;
    int64_t calls;
    int64_t acc;
} req_ctx;

static int32_t cb_add_scaled(void* user_ctx, hostmod_instance* inst, int32_t x, double d, int64_t* out_0) {
    (void)inst;
    req_ctx* ctx = (req_ctx*)user_ctx;
    ctx->calls++;
    int64_t v = ctx->household_id * 1000 + (int64_t)x + (int64_t)d;
    ctx->acc += v;
    *out_0 = v;
    return SMITH_AOT_OK;
}

static int32_t cb_sum_bytes(void* user_ctx, hostmod_instance* inst, int32_t ptr, int32_t len, int32_t* out_0) {
    req_ctx* ctx = (req_ctx*)user_ctx;
    uint8_t* mem = hostmod_memory_data(inst);
    size_t mlen = hostmod_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) {
        return SMITH_AOT_ERR_TRAP;
    }
    int32_t sum = 0;
    for (int32_t i = 0; i < len; i++) {
        sum += mem[ptr + i];
    }
    ctx->calls++;
    *out_0 = sum;
    return SMITH_AOT_OK;
}

static int32_t cb_divmod(void* user_ctx, hostmod_instance* inst, int32_t a, int32_t b, int32_t* out_0, int32_t* out_1) {
    (void)user_ctx;
    (void)inst;
    if (b == 0) return 77;
    *out_0 = a / b;
    *out_1 = a % b;
    return SMITH_AOT_OK;
}

static int32_t cb_many_host_args(
    void* user_ctx,
    hostmod_instance* inst,
    int32_t a0, int32_t a1, int32_t a2, int32_t a3, int32_t a4, int32_t a5,
    double d,
    int64_t* out_0
) {
    (void)inst;
    req_ctx* ctx = (req_ctx*)user_ctx;
    *out_0 = ctx->household_id + a0 + a1 + a2 + a3 + a4 + a5 + (int64_t)d;
    return SMITH_AOT_OK;
}

static int32_t cb_maybe_fail(void* user_ctx, hostmod_instance* inst, int32_t x, int32_t* out_0) {
    (void)user_ctx;
    (void)inst;
    if (x < 0) return 42;
    *out_0 = x * 3;
    return SMITH_AOT_OK;
}

static hostmod_hosts make_hosts(void) {
    hostmod_hosts h;
    h.env_add_scaled = cb_add_scaled;
    h.smith_plugin_mem_sum_bytes = cb_sum_bytes;
    h.env_divmod = cb_divmod;
    h.env_many_host_args = cb_many_host_args;
    h.env_maybe_fail = cb_maybe_fail;
    h.env_optional_cb = NULL;
    return h;
}

typedef struct {
    int id;
    int failed;
} worker_arg;

static void* worker_main(void* raw) {
    worker_arg* arg = (worker_arg*)raw;
    req_ctx ctx1 = { .household_id = arg->id * 10, .calls = 0, .acc = 0 };
    req_ctx ctx2 = { .household_id = arg->id * 100, .calls = 0, .acc = 0 };
    hostmod_hosts h = make_hosts();
    hostmod_instance* inst = hostmod_new_with_hosts(&h, &ctx1);
    if (!inst) { arg->failed = 1; return NULL; }

    int64_t expected_acc1 = 0;
    for (int i = 1; i <= 150; i++) {
        int64_t r = 0;
        if (hostmod_call_run_add_scaled(inst, i, 2.0, &r) != SMITH_AOT_OK) {
            arg->failed = 2;
            hostmod_free(inst);
            return NULL;
        }
        int64_t want = ctx1.household_id * 1000 + i + 2;
        if (r != want + 1) {
            arg->failed = 3;
            hostmod_free(inst);
            return NULL;
        }
        expected_acc1 += want;
    }
    if (ctx1.calls != 150 || ctx1.acc != expected_acc1) {
        arg->failed = 4;
        hostmod_free(inst);
        return NULL;
    }

    // Swap user_ctx mid-flight on the same pooled instance.
    hostmod_set_user_ctx(inst, &ctx2);
    if (hostmod_get_user_ctx(inst) != &ctx2) {
        arg->failed = 5;
        hostmod_free(inst);
        return NULL;
    }
    int64_t expected_acc2 = 0;
    for (int i = 1; i <= 100; i++) {
        int64_t r = 0;
        if (hostmod_call_run_add_scaled(inst, i, 5.0, &r) != SMITH_AOT_OK) {
            arg->failed = 6;
            hostmod_free(inst);
            return NULL;
        }
        int64_t want = ctx2.household_id * 1000 + i + 5;
        if (r != want + 1) {
            arg->failed = 7;
            hostmod_free(inst);
            return NULL;
        }
        expected_acc2 += want;
    }
    if (ctx2.calls != 100 || ctx2.acc != expected_acc2 || ctx1.calls != 150) {
        arg->failed = 8;
        hostmod_free(inst);
        return NULL;
    }

    hostmod_free(inst);
    return NULL;
}

int main(void) {
    req_ctx ctx = { .household_id = 7, .calls = 0, .acc = 0 };
    hostmod_hosts h = make_hosts();
    hostmod_instance* inst = hostmod_new_with_hosts(&h, &ctx);
    CHECK(inst != NULL, "new_with_hosts failed");
    CHECK(hostmod_get_user_ctx(inst) == &ctx, "get_user_ctx mismatch");
    CHECK(hostmod_memory_data(inst) != NULL, "memory_data NULL");
    CHECK(hostmod_memory_len(inst) == 65536, "memory_len != 65536");

    // 1. Numeric + float + user_ctx callback.
    int64_t r64 = 0;
    CHECK(hostmod_call_run_add_scaled(inst, 10, 3.0, &r64) == SMITH_AOT_OK && r64 == 7014, "add_scaled");

    // 2. Memory-reading callback over active data segment "HELLO" at offset 16.
    int32_t sum = 0;
    int32_t hello_sum = 'H' + 'E' + 'L' + 'L' + 'O';
    CHECK(hostmod_call_run_sum_bytes(inst, 16, 5, &sum) == SMITH_AOT_OK && sum == hello_sum, "sum_bytes");

    // 3. Multi-result host callback.
    int32_t q = 0, rem = 0;
    CHECK(hostmod_call_run_divmod(inst, 29, 6, &q, &rem) == SMITH_AOT_OK && q == 4 && rem == 5, "divmod");
    CHECK(hostmod_call_run_divmod(inst, 29, 0, &q, &rem) == 77, "divmod custom error");
    CHECK(hostmod_last_error(inst) == 77, "last_error after custom error");

    // 4. Stack-spilled >6 int args + float + out ptr.
    CHECK(hostmod_call_run_many(inst, 1, 2, 3, 4, 5, 6, 100.0, &r64) == SMITH_AOT_OK && r64 == 128, "many_host_args");

    // 5. Non-zero error code propagation and clean recovery.
    int32_t r32 = 0;
    CHECK(hostmod_call_run_maybe_fail(inst, -1, &r32) == 42, "maybe_fail trap");
    CHECK(hostmod_last_error(inst) == 42, "last_error == 42");
    CHECK(hostmod_call_run_maybe_fail(inst, 5, &r32) == SMITH_AOT_OK && r32 == 115, "recover after host error");

    // 6. NULL callback pointer traps cleanly with SMITH_AOT_ERR_TRAP.
    CHECK(hostmod_call_run_optional(inst, 9, &r32) == SMITH_AOT_ERR_TRAP, "null callback traps");
    CHECK(hostmod_last_error(inst) == SMITH_AOT_ERR_TRAP, "last_error after null callback");
    CHECK(hostmod_call_run_maybe_fail(inst, 2, &r32) == SMITH_AOT_OK && r32 == 106, "recover after null trap");

    hostmod_free(inst);

    // 7. Instance created with hostmod_new() (NULL hosts) traps cleanly on import call.
    hostmod_instance* no_hosts = hostmod_new();
    CHECK(no_hosts != NULL, "hostmod_new failed");
    CHECK(hostmod_call_run_maybe_fail(no_hosts, 1, &r32) == SMITH_AOT_ERR_TRAP, "no_hosts traps cleanly");
    hostmod_free(no_hosts);

    // 8. 8 concurrent pthreads with isolated per-thread user_ctx & mid-flight swap.
    pthread_t threads[8];
    worker_arg args[8];
    for (int i = 0; i < 8; i++) {
        args[i].id = i + 1;
        args[i].failed = 0;
        CHECK(pthread_create(&threads[i], NULL, worker_main, &args[i]) == 0, "pthread_create");
    }
    for (int i = 0; i < 8; i++) {
        CHECK(pthread_join(threads[i], NULL) == 0, "pthread_join");
        CHECK(args[i].failed == 0, "worker thread isolation failed");
    }

    printf("HOSTS_ALL_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write driver.c");

    let cc_out = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-pthread")
            .arg("-I")
            .arg(&dir)
            .arg(&driver_path)
            .arg(&archive_path)
            .arg("-o")
            .arg(&exe_path),
        true,
    )
    .expect("compile C host callback driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C host callback driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C host callback driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "HOSTS_ALL_OK"
    );
}

fn bytecode_embed_component_staticlib_c_link() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    // Real Smith component with an unhandled algebraic effect taking `str`
    // (which emits a 3-module indirect-table trampoline component!) and a `pub fn`
    // export taking `str` and returning `i64`.
    let src = br#"
effect Ui {
  fn measure(label: str) -> i64
}

pub fn width(title: str) -> i64 <Ui, Alloc> {
  w = measure(title)
  if w >= -1000000 and w <= 1000000 {
    w + 10
  } else {
    0
  }
}
"#;
    let compiled = smith::compile_component(src).expect("compile_component");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_comp_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let comp_path = dir.join(format!("ui_plugin.{}sm", "wa"));
    fs::write(&comp_path, &compiled.bytes).expect("write component binary");

    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let build_out = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&comp_path)
            .arg("--emit")
            .arg("staticlib")
            .arg("-o")
            .arg(&dir),
        true,
    )
    .expect("run smith build <component> --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build component --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libui_plugin.a");
    let header_path = dir.join("ui_plugin.h");
    assert!(archive_path.is_file());
    assert!(header_path.is_file());

    let driver_c = r#"
#include "ui_plugin.h"
#include <stdio.h>
#include <string.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

typedef struct {
    int64_t scale;
    int fail_code;
} ui_ctx;

static int32_t host_measure(
    void* user_ctx,
    ui_plugin_instance* inst,
    int32_t ptr,
    int32_t len,
    int64_t* out_0
) {
    ui_ctx* ctx = (ui_ctx*)user_ctx;
    if (ctx->fail_code != 0) {
        return ctx->fail_code;
    }
    uint8_t* mem = ui_plugin_memory_data(inst);
    size_t mlen = ui_plugin_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) {
        return SMITH_AOT_ERR_TRAP;
    }
    if (len != 11 || memcmp(mem + ptr, "hello world", 11) != 0) {
        return 99;
    }
    *out_0 = (int64_t)len * ctx->scale;
    return SMITH_AOT_OK;
}

int main(void) {
    ui_ctx ctx = { .scale = 3, .fail_code = 0 };
    ui_plugin_hosts hosts = { .ui_measure = host_measure };
    ui_plugin_instance* inst = ui_plugin_new_with_hosts(&hosts, &ctx);
    CHECK(inst != NULL, "ui_plugin_new_with_hosts failed");

    const char* msg = "hello world";
    int32_t len = (int32_t)strlen(msg);
    int32_t ptr = 0;
    CHECK(ui_plugin_call_cabi_realloc(inst, 0, 0, 1, len, &ptr) == SMITH_AOT_OK, "cabi_realloc");
    uint8_t* mem = ui_plugin_memory_data(inst);
    CHECK(mem != NULL && (size_t)(ptr + len) <= ui_plugin_memory_len(inst), "memory bounds");
    memcpy(mem + ptr, msg, (size_t)len);

    int64_t w = 0;
    CHECK(ui_plugin_call_width(inst, ptr, len, &w) == SMITH_AOT_OK, "call width");
    CHECK(w == 11 * 3 + 10, "width result mismatch");

    // Swap user_ctx to scale = 5 and re-invoke.
    ui_ctx ctx2 = { .scale = 5, .fail_code = 0 };
    ui_plugin_set_user_ctx(inst, &ctx2);
    CHECK(ui_plugin_call_width(inst, ptr, len, &w) == SMITH_AOT_OK && w == 11 * 5 + 10, "width scale 5");

    // Propagate host error cleanly without aborting.
    ctx2.fail_code = 55;
    CHECK(ui_plugin_call_width(inst, ptr, len, &w) == 55, "host error trap");
    CHECK(ui_plugin_last_error(inst) == 55, "last_error == 55");

    ui_plugin_free(inst);
    printf("COMP_ALL_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write component driver.c");

    let cc_out = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-pthread")
            .arg("-I")
            .arg(&dir)
            .arg(&driver_path)
            .arg(&archive_path)
            .arg("-o")
            .arg(&exe_path),
        true,
    )
    .expect("compile C component driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C component driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C component driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "COMP_ALL_OK"
    );
}

fn bytecode_embed_multi_instance_trap_propagation() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    fn push_u32(out: &mut Vec<u8>, mut v: u32) {
        loop {
            let mut b = (v & 0x7f) as u8;
            v >>= 7;
            if v != 0 {
                b |= 0x80;
            }
            out.push(b);
            if v == 0 {
                break;
            }
        }
    }
    fn push_name(out: &mut Vec<u8>, s: &str) {
        push_u32(out, s.len() as u32);
        out.extend_from_slice(s.as_bytes());
    }
    fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
        out.push(id);
        push_u32(out, payload.len() as u32);
        out.extend_from_slice(payload);
    }

    // Core module 0 (`callee`): exports `div_s(a: i32, b: i32) -> i32` (traps on b == 0).
    let mut mod_a = b"\0asm\x01\0\0\0".to_vec();
    push_section(&mut mod_a, 1, &[1, 0x60, 2, 0x7F, 0x7F, 1, 0x7F]);
    push_section(&mut mod_a, 3, &[1, 0]);
    let mut ea = vec![1];
    push_name(&mut ea, "div_s");
    ea.extend_from_slice(&[0x00, 0]);
    push_section(&mut mod_a, 7, &ea);
    // local.get 0; local.get 1; i32.div_s (0x6D); end
    let ba = vec![0x00, 0x20, 0x00, 0x20, 0x01, 0x6D, 0x0B];
    let mut ca = vec![1];
    push_u32(&mut ca, ba.len() as u32);
    ca.extend_from_slice(&ba);
    push_section(&mut mod_a, 10, &ca);

    // Core module 1 (`caller`): imports `("math", "div_s")` (wired via CanonLower(CanonLift)),
    // exports `compute(a: i32, b: i32) -> i32` = `div_s(a, b) + 1`.
    let mut mod_b = b"\0asm\x01\0\0\0".to_vec();
    push_section(&mut mod_b, 1, &[1, 0x60, 2, 0x7F, 0x7F, 1, 0x7F]);
    let mut ib = vec![1];
    push_name(&mut ib, "math");
    push_name(&mut ib, "div_s");
    ib.extend_from_slice(&[0x00, 0]);
    push_section(&mut mod_b, 2, &ib);
    push_section(&mut mod_b, 3, &[1, 0]);
    let mut eb = vec![1];
    push_name(&mut eb, "compute");
    eb.extend_from_slice(&[0x00, 1]);
    push_section(&mut mod_b, 7, &eb);
    // local.get 0; local.get 1; call 0; i32.const 1; i32.add; end
    let bb = vec![0x00, 0x20, 0x00, 0x20, 0x01, 0x10, 0x00, 0x41, 0x01, 0x6A, 0x0B];
    let mut cb = vec![1];
    push_u32(&mut cb, bb.len() as u32);
    cb.extend_from_slice(&bb);
    push_section(&mut mod_b, 10, &cb);

    let mut comp = vec![0x00, b'a', b's', b'm', 0x0d, 0x00, 0x01, 0x00];
    push_section(&mut comp, 1, &mod_a); // core mod 0
    push_section(&mut comp, 1, &mod_b); // core mod 1
    // core inst 0 = instantiate mod 0
    push_section(&mut comp, 2, &[1, 0x00, 0, 0]);
    // alias "div_s" from core inst 0 -> core func 0
    let mut al0 = vec![1, 0x00, 0x00, 0x01, 0];
    push_name(&mut al0, "div_s");
    push_section(&mut comp, 6, &al0);
    // type 0: func(a: s32, b: s32) -> s32
    let mut ft = vec![1, 0x40, 2];
    push_name(&mut ft, "a");
    ft.push(0x7A);
    push_name(&mut ft, "b");
    ft.extend_from_slice(&[0x7A, 0x00, 0x7A]);
    push_section(&mut comp, 7, &ft);
    // canon lift core func 0 -> comp func 0
    push_section(&mut comp, 8, &[1, 0x00, 0x00, 0, 0, 0]);
    // canon lower comp func 0 -> core func 1 (exercises CanonLower->CanonLift dep tracking!)
    push_section(&mut comp, 8, &[1, 0x01, 0x00, 0, 0]);
    // core inst 1 = inline export bag { "div_s" => core func 1 }
    let mut bag = vec![1, 0x01, 1];
    push_name(&mut bag, "div_s");
    bag.extend_from_slice(&[0x00, 1]);
    push_section(&mut comp, 2, &bag);
    // core inst 2 = instantiate mod 1 with ("math", core inst 1)
    let mut ci2 = vec![1, 0x00, 1, 1];
    push_name(&mut ci2, "math");
    ci2.extend_from_slice(&[0x12, 1]);
    push_section(&mut comp, 2, &ci2);
    // alias "compute" from core inst 2 -> core func 2
    let mut al1 = vec![1, 0x00, 0x00, 0x01, 2];
    push_name(&mut al1, "compute");
    push_section(&mut comp, 6, &al1);
    // canon lift core func 2 -> comp func 1
    push_section(&mut comp, 8, &[1, 0x00, 0x00, 2, 0, 0]);
    // export "compute" -> comp func 1
    let mut exp = vec![1, 0x00];
    push_name(&mut exp, "compute");
    exp.extend_from_slice(&[0x01, 1, 0x00]);
    push_section(&mut comp, 11, &exp);

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_multi_comp_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let comp_path = dir.join(format!("multi_comp.{}sm", "wa"));
    fs::write(&comp_path, &comp).expect("write multi-instance component");

    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let build_out = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&comp_path)
            .arg("--emit")
            .arg("staticlib")
            .arg("-o")
            .arg(&dir),
        true,
    )
    .expect("run smith build multi_comp --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build multi_comp --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libmulti_comp.a");
    let header_path = dir.join("multi_comp.h");
    assert!(archive_path.is_file());
    assert!(header_path.is_file());

    let driver_c = r#"
#include "multi_comp.h"
#include <stdio.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

int main(void) {
    multi_comp_instance* inst = multi_comp_new();
    CHECK(inst != NULL, "multi_comp_new failed");

    int32_t out = 0;
    CHECK(multi_comp_call_compute(inst, 20, 4, &out) == SMITH_AOT_OK && out == 6, "compute(20, 4)");

    // Callee instance div-by-zero trap must propagate cleanly through cross-instance shim.
    out = -1;
    CHECK(multi_comp_call_compute(inst, 20, 0, &out) == SMITH_AOT_ERR_TRAP, "callee trap propagated");
    CHECK(multi_comp_last_error(inst) == SMITH_AOT_ERR_TRAP, "last_error after callee trap");

    // Clean recovery on the same multi-instance component after trap.
    CHECK(multi_comp_call_compute(inst, 15, 3, &out) == SMITH_AOT_OK && out == 6, "recover after callee trap");
    CHECK(multi_comp_last_error(inst) == SMITH_AOT_OK, "last_error cleared");

    multi_comp_free(inst);
    printf("MULTI_COMP_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write multi_comp driver.c");

    let cc_out = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-I")
            .arg(&dir)
            .arg(&driver_path)
            .arg(&archive_path)
            .arg("-o")
            .arg(&exe_path),
        true,
    )
    .expect("compile C multi_comp driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C multi_comp driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C multi_comp driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "MULTI_COMP_OK"
    );
}
