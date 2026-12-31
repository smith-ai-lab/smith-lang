//! End-to-end tests for embeddable bytecode AOT static library emission
//! (`--emit staticlib`: `lib<name>.a` + `<name>.h`), per-instance lifecycle,
//! concurrent multi-instance execution, and non-fatal in-process trap return.

use std::fs;
use std::process::Command;

use smith::bytecode_decode::{
    self, DataMode, DataSegment, ElemItems, ElemMode, ElemSegment, Export, ExportKind, FuncBody,
    FuncType, Global, GlobalType, Instr, Limits, MemArg, RefType, TableType, ValType, WasmModule,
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
];

pub const MACHINE: &[Test] = &[(
    "bytecode_embed_c_link_concurrent_and_traps",
    bytecode_embed_c_link_concurrent_and_traps,
)];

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
