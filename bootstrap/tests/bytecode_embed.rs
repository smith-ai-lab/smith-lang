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
    EmbedOptions, SMITH_AOT_ERR_OOM, SMITH_AOT_ERR_OUT_OF_FUEL, SMITH_AOT_ERR_TRAP, SMITH_AOT_OK,
    lower_embeddable,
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
    (
        "bytecode_embed_abi_json_manifest",
        bytecode_embed_abi_json_manifest,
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
    (
        "bytecode_embed_sandbox_fuel_and_memory_cap",
        bytecode_embed_sandbox_fuel_and_memory_cap,
    ),
    (
        "bytecode_embed_multi_instance_sandbox_fuel_and_cap",
        bytecode_embed_multi_instance_sandbox_fuel_and_cap,
    ),
    (
        "bytecode_embed_smith_source_direct_staticlib",
        bytecode_embed_smith_source_direct_staticlib,
    ),
    (
        "bytecode_embed_cli_abi_json_manifest",
        bytecode_embed_cli_abi_json_manifest,
    ),
    (
        "bytecode_embed_staticlib_comdat_dedup",
        bytecode_embed_staticlib_comdat_dedup,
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
    assert!(header.contains(&format!(
        "#define SMITH_AOT_ERR_OUT_OF_FUEL {SMITH_AOT_ERR_OUT_OF_FUEL}"
    )));
    assert!(header.contains("typedef struct my_plugin_instance my_plugin_instance;"));
    assert!(header.contains("typedef struct my_plugin_config {"));
    assert!(header.contains("my_plugin_instance* my_plugin_new(void);"));
    assert!(header.contains(
        "my_plugin_instance* my_plugin_new_with_config(const my_plugin_hosts* hosts, void* user_ctx, const my_plugin_config* config);"
    ));
    assert!(header.contains("void my_plugin_free(my_plugin_instance* inst);"));
    assert!(header.contains("int32_t my_plugin_last_error(const my_plugin_instance* inst);"));
    assert!(header.contains("void my_plugin_set_fuel(my_plugin_instance* inst, uint64_t fuel);"));
    assert!(header.contains("void my_plugin_clear_fuel(my_plugin_instance* inst);"));
    assert!(header.contains("uint64_t my_plugin_remaining_fuel(const my_plugin_instance* inst);"));
    assert!(header.contains(
        "void my_plugin_set_max_memory_pages(my_plugin_instance* inst, uint32_t max_pages);"
    ));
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
            // Verify ELF64 emits SHT_GROUP (17) COMDAT sections and content-addressed `smith_shared_` symbols.
            let e_shoff = u64::from_le_bytes(obj[40..48].try_into().unwrap()) as usize;
            let e_shentsize = u16::from_le_bytes([obj[58], obj[59]]) as usize;
            let e_shnum = u16::from_le_bytes([obj[60], obj[61]]) as usize;
            let mut group_count = 0usize;
            for i in 0..e_shnum {
                let off = e_shoff + i * e_shentsize;
                let sh_type = u32::from_le_bytes(obj[off + 4..off + 8].try_into().unwrap());
                if sh_type == 17 {
                    group_count += 1;
                }
            }
            assert!(
                group_count > 0,
                "expected SHT_GROUP COMDAT sections in ELF object for {target:?}"
            );
            assert!(
                obj.windows(b"smith_shared_".len())
                    .any(|w| w == b"smith_shared_"),
                "expected smith_shared_ COMDAT symbols in ELF object for {target:?}"
            );
        } else {
            let filetype = u32::from_le_bytes([obj[12], obj[13], obj[14], obj[15]]);
            assert_eq!(filetype, 1, "expected MH_OBJECT for {target:?}");
            let flags = u32::from_le_bytes([obj[24], obj[25], obj[26], obj[27]]);
            assert_ne!(
                flags & 0x0000_2000,
                0,
                "expected MH_SUBSECTIONS_VIA_SYMBOLS flag in Mach-O object for {target:?}"
            );
            assert!(
                obj.windows(b"_smith_shared_".len())
                    .any(|w| w == b"_smith_shared_"),
                "expected _smith_shared_ weak-def symbols in Mach-O object for {target:?}"
            );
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
            let magic = 0xfeed_facfu32.to_le_bytes();
            let pos = archive
                .windows(4)
                .position(|w| w == magic)
                .expect("Mach-O member magic in archive");
            assert_eq!(
                pos % 8,
                0,
                "64-bit Mach-O archive member must be 8-byte aligned for {target:?} (offset {pos})"
            );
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

fn bytecode_embed_sandbox_fuel_and_memory_cap() {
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

    // Core module with memory (min=2, max=None) and 6 exports:
    //   0: inf_loop() -> ()
    //   1: count_loop(n: i32) -> i32
    //   2: recurse(n: i32) -> i32
    //   3: grow_mem(delta: i32) -> i32
    //   4: mem_size() -> i32
    //   5: mem_bomb() -> i32
    let mut m = b"\0asm\x01\0\0\0".to_vec();
    // Types: 0: () -> (), 1: (i32) -> i32, 2: () -> i32
    push_section(
        &mut m,
        1,
        &[
            3, 0x60, 0, 0, // type 0
            0x60, 1, 0x7F, 1, 0x7F, // type 1
            0x60, 0, 1, 0x7F, // type 2
        ],
    );
    // Functions: 6 defined
    push_section(&mut m, 3, &[6, 0, 1, 1, 1, 2, 2]);
    // Memory: 1 memory, flags=0x00 (no max), min=2 pages
    push_section(&mut m, 5, &[1, 0x00, 2]);
    // Exports
    let mut exps = vec![6];
    for (name, idx) in [
        ("inf_loop", 0u8),
        ("count_loop", 1),
        ("recurse", 2),
        ("grow_mem", 3),
        ("mem_size", 4),
        ("mem_bomb", 5),
    ] {
        push_name(&mut exps, name);
        exps.extend_from_slice(&[0x00, idx]);
    }
    push_section(&mut m, 7, &exps);

    // Code bodies:
    let bodies: Vec<Vec<u8>> = vec![
        // 0: inf_loop(): loop (br 0) end
        vec![0x00, 0x03, 0x40, 0x0C, 0x00, 0x0B, 0x0B],
        // 1: count_loop(n): local i=0; block { loop { if !(i<n) br 1; i+=1; br 0 } }; return i
        vec![
            0x01, 0x01, 0x7F, // 1 local of i32
            0x02, 0x40, 0x03, 0x40, // block, loop
            0x20, 0x01, 0x20, 0x00, 0x48, 0x45, 0x0D, 0x01, // !(i < n) -> br_if 1
            0x20, 0x01, 0x41, 0x01, 0x6A, 0x21, 0x01, // i = i + 1
            0x0C, 0x00, // br 0
            0x0B, 0x0B, // end loop, end block
            0x20, 0x01, 0x0B, // local.get 1, end
        ],
        // 2: recurse(n): if n == 0 { 0 } else { 1 + recurse(n - 1) }
        vec![
            0x00, // 0 locals
            0x20, 0x00, 0x45, // n == 0
            0x04, 0x7F, // if (result i32)
            0x41, 0x00, // 0
            0x05, // else
            0x20, 0x00, 0x41, 0x01, 0x6B, // n - 1
            0x10, 0x02, // call recurse
            0x41, 0x01, 0x6A, // + 1
            0x0B, 0x0B, // end if, end fn
        ],
        // 3: grow_mem(delta): memory.grow(delta)
        vec![0x00, 0x20, 0x00, 0x40, 0x00, 0x0B],
        // 4: mem_size(): memory.size
        vec![0x00, 0x3F, 0x00, 0x0B],
        // 5: mem_bomb(): local count=0; loop { if memory.grow(1) == -1 break; count += 1 }; return count
        vec![
            0x01, 0x01, 0x7F, // 1 local of i32
            0x02, 0x40, 0x03, 0x40, // block, loop
            0x41, 0x01, 0x40, 0x00, // memory.grow(1)
            0x41, 0x7F, 0x46, 0x0D, 0x01, // == -1 -> br_if 1
            0x20, 0x00, 0x41, 0x01, 0x6A, 0x21, 0x00, // count += 1
            0x0C, 0x00, // br 0
            0x0B, 0x0B, // end loop, end block
            0x20, 0x00, 0x0B, // return count
        ],
    ];
    let mut code = Vec::new();
    push_u32(&mut code, bodies.len() as u32);
    for b in &bodies {
        push_u32(&mut code, b.len() as u32);
        code.extend_from_slice(b);
    }
    push_section(&mut m, 10, &code);

    let decoded = bytecode_decode::decode_module(&m).expect("decode sandbox module");
    bytecode_decode::validate_module(&decoded).expect("validate sandbox module");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_sandbox_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let mod_path = dir.join(format!("sandbox.{}sm", "wa"));
    fs::write(&mod_path, &m).expect("write sandbox module");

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
    .expect("run smith build sandbox --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build sandbox --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libsandbox.a");
    let header_path = dir.join("sandbox.h");
    assert!(archive_path.is_file());
    assert!(header_path.is_file());

    let driver_c = r#"
#include "sandbox.h"
#include <stdio.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

int main(void) {
    // 1. Initial memory cap check: module min_pages = 2 > max_memory_pages = 1 -> NULL without allocating.
    sandbox_config too_small = { .initial_fuel = 0, .max_memory_pages = 1, .enable_fuel = 0 };
    CHECK(sandbox_new_with_config(NULL, NULL, &too_small) == NULL, "min_pages > cap must return NULL");

    // 2. Memory bomb capped at max_memory_pages = 4.
    sandbox_config cap4 = { .initial_fuel = 0, .max_memory_pages = 4, .enable_fuel = 0 };
    sandbox_instance* inst = sandbox_new_with_config(NULL, NULL, &cap4);
    CHECK(inst != NULL, "new_with_config cap4");
    int32_t r = 0;
    CHECK(sandbox_call_mem_size(inst, &r) == SMITH_AOT_OK && r == 2, "initial mem_size == 2");
    CHECK(sandbox_call_grow_mem(inst, 1, &r) == SMITH_AOT_OK && r == 2, "grow 2->3");
    CHECK(sandbox_call_grow_mem(inst, 1, &r) == SMITH_AOT_OK && r == 3, "grow 3->4");
    CHECK(sandbox_call_grow_mem(inst, 1, &r) == SMITH_AOT_OK && r == -1, "grow past cap returns -1");
    CHECK(sandbox_call_mem_size(inst, &r) == SMITH_AOT_OK && r == 4, "mem_size capped at 4");
    CHECK(sandbox_memory_len(inst) == 4 * 65536, "memory_len == 4 pages");

    // Raise runtime cap to 6 and run memory bomb loop: grows 2 more pages then stops cleanly.
    sandbox_set_max_memory_pages(inst, 6);
    CHECK(sandbox_call_mem_bomb(inst, &r) == SMITH_AOT_OK && r == 2, "mem_bomb capped at 6");
    CHECK(sandbox_call_mem_size(inst, &r) == SMITH_AOT_OK && r == 6, "mem_size == 6");

    // Lower runtime cap below current size: grow(0) returns current size, grow(1) returns -1.
    sandbox_set_max_memory_pages(inst, 3);
    CHECK(sandbox_call_grow_mem(inst, 0, &r) == SMITH_AOT_OK && r == 6, "grow(0) returns current size");
    CHECK(sandbox_call_grow_mem(inst, 1, &r) == SMITH_AOT_OK && r == -1, "grow(1) refused below cap");

    // 3. Deterministic fuel metering on infinite loop.
    sandbox_set_fuel(inst, 50);
    CHECK(sandbox_remaining_fuel(inst) == 50, "remaining_fuel == 50");
    CHECK(sandbox_call_inf_loop(inst) == SMITH_AOT_ERR_OUT_OF_FUEL, "inf_loop traps out of fuel");
    CHECK(sandbox_last_error(inst) == SMITH_AOT_ERR_OUT_OF_FUEL, "last_error == OUT_OF_FUEL");
    CHECK(sandbox_remaining_fuel(inst) == 0, "remaining_fuel == 0 after inf_loop");

    // 4. Armed with 0 fuel traps immediately on first call.
    sandbox_set_fuel(inst, 0);
    CHECK(sandbox_call_mem_size(inst, &r) == SMITH_AOT_ERR_OUT_OF_FUEL, "0 fuel traps immediately");
    CHECK(sandbox_remaining_fuel(inst) == 0, "remaining_fuel == 0");

    // 5. Refuel and verify exact deterministic decrement.
    sandbox_set_fuel(inst, 1000);
    CHECK(sandbox_call_count_loop(inst, 10, &r) == SMITH_AOT_OK && r == 10, "count_loop(10)");
    // 1 (fn entry) + 11 (loop header checks for i=0..=10) = 12 fuel consumed.
    CHECK(sandbox_remaining_fuel(inst) == 988, "exact remaining_fuel == 988");

    // 6. Deep recursion traps deterministically before blowing the stack.
    sandbox_set_fuel(inst, 200);
    CHECK(sandbox_call_recurse(inst, 1000000, &r) == SMITH_AOT_ERR_OUT_OF_FUEL, "deep recursion traps out of fuel");
    CHECK(sandbox_last_error(inst) == SMITH_AOT_ERR_OUT_OF_FUEL, "last_error after recursion");
    CHECK(sandbox_remaining_fuel(inst) == 0, "remaining_fuel == 0 after recursion");

    // 7. Disable fuel metering with clear_fuel.
    sandbox_clear_fuel(inst);
    CHECK(sandbox_call_count_loop(inst, 500, &r) == SMITH_AOT_OK && r == 500, "clear_fuel allows unlimited loop");

    // 8. NULL safety.
    CHECK(sandbox_remaining_fuel(NULL) == 0, "remaining_fuel(NULL) == 0");
    sandbox_set_fuel(NULL, 10);
    sandbox_clear_fuel(NULL);
    sandbox_set_max_memory_pages(NULL, 2);
    sandbox_free(inst);

    // 9. Initial config with enable_fuel = 1 & initial_fuel = 0 traps immediately.
    sandbox_config zero_fuel = { .initial_fuel = 0, .max_memory_pages = 0, .enable_fuel = 1 };
    sandbox_instance* inst2 = sandbox_new_with_config(NULL, NULL, &zero_fuel);
    CHECK(inst2 != NULL, "new_with_config zero_fuel");
    CHECK(sandbox_call_mem_size(inst2, &r) == SMITH_AOT_ERR_OUT_OF_FUEL, "config zero_fuel traps");
    sandbox_free(inst2);

    // 10. Backwards compatibility: _new() is uncapped and unmetered.
    sandbox_instance* compat = sandbox_new();
    CHECK(compat != NULL, "sandbox_new()");
    CHECK(sandbox_call_count_loop(compat, 200, &r) == SMITH_AOT_OK && r == 200, "compat count_loop");
    CHECK(sandbox_call_grow_mem(compat, 3, &r) == SMITH_AOT_OK && r == 2, "compat grow_mem");
    sandbox_free(compat);

    printf("SANDBOX_ALL_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write sandbox driver.c");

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
    .expect("compile C sandbox driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C sandbox driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C sandbox driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "SANDBOX_ALL_OK"
    );
}

fn bytecode_embed_multi_instance_sandbox_fuel_and_cap() {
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

    // Core module 0 (`worker`): memory (min=1, max=16), exports `spin_and_grow(iters: i32, delta: i32) -> i32`.
    let mut mod_a = b"\0asm\x01\0\0\0".to_vec();
    push_section(&mut mod_a, 1, &[1, 0x60, 2, 0x7F, 0x7F, 1, 0x7F]);
    push_section(&mut mod_a, 3, &[1, 0]);
    push_section(&mut mod_a, 5, &[1, 0x01, 1, 16]);
    let mut ea = vec![1];
    push_name(&mut ea, "spin_and_grow");
    ea.extend_from_slice(&[0x00, 0]);
    push_section(&mut mod_a, 7, &ea);
    // local i=0; loop until i >= iters { i += 1 }; return memory.grow(delta)
    let ba = vec![
        0x01, 0x01, 0x7F, // 1 local (idx 2 = i)
        0x02, 0x40, 0x03, 0x40, // block, loop
        0x20, 0x02, 0x20, 0x00, 0x48, 0x45, 0x0D, 0x01, // !(i < iters) -> br_if 1
        0x20, 0x02, 0x41, 0x01, 0x6A, 0x21, 0x02, // i += 1
        0x0C, 0x00, // br 0
        0x0B, 0x0B, // end loop, end block
        0x20, 0x01, 0x40, 0x00, // memory.grow(delta)
        0x0B,
    ];
    let mut ca = vec![1];
    push_u32(&mut ca, ba.len() as u32);
    ca.extend_from_slice(&ba);
    push_section(&mut mod_a, 10, &ca);

    // Core module 1 (`facade`): imports `("worker", "spin_and_grow")`, exports `run(iters, delta) -> i32`.
    let mut mod_b = b"\0asm\x01\0\0\0".to_vec();
    push_section(&mut mod_b, 1, &[1, 0x60, 2, 0x7F, 0x7F, 1, 0x7F]);
    let mut ib = vec![1];
    push_name(&mut ib, "worker");
    push_name(&mut ib, "spin_and_grow");
    ib.extend_from_slice(&[0x00, 0]);
    push_section(&mut mod_b, 2, &ib);
    push_section(&mut mod_b, 3, &[1, 0]);
    let mut eb = vec![1];
    push_name(&mut eb, "run");
    eb.extend_from_slice(&[0x00, 1]);
    push_section(&mut mod_b, 7, &eb);
    let bb = vec![0x00, 0x20, 0x00, 0x20, 0x01, 0x10, 0x00, 0x0B];
    let mut cb = vec![1];
    push_u32(&mut cb, bb.len() as u32);
    cb.extend_from_slice(&bb);
    push_section(&mut mod_b, 10, &cb);

    let mut comp = vec![0x00, b'a', b's', b'm', 0x0d, 0x00, 0x01, 0x00];
    push_section(&mut comp, 1, &mod_a);
    push_section(&mut comp, 1, &mod_b);
    push_section(&mut comp, 2, &[1, 0x00, 0, 0]);
    let mut al0 = vec![1, 0x00, 0x00, 0x01, 0];
    push_name(&mut al0, "spin_and_grow");
    push_section(&mut comp, 6, &al0);
    let mut ft = vec![1, 0x40, 2];
    push_name(&mut ft, "iters");
    ft.push(0x7A);
    push_name(&mut ft, "delta");
    ft.extend_from_slice(&[0x7A, 0x00, 0x7A]);
    push_section(&mut comp, 7, &ft);
    push_section(&mut comp, 8, &[1, 0x00, 0x00, 0, 0, 0]);
    push_section(&mut comp, 8, &[1, 0x01, 0x00, 0, 0]);
    let mut bag = vec![1, 0x01, 1];
    push_name(&mut bag, "spin_and_grow");
    bag.extend_from_slice(&[0x00, 1]);
    push_section(&mut comp, 2, &bag);
    let mut ci2 = vec![1, 0x00, 1, 1];
    push_name(&mut ci2, "worker");
    ci2.extend_from_slice(&[0x12, 1]);
    push_section(&mut comp, 2, &ci2);
    let mut al1 = vec![1, 0x00, 0x00, 0x01, 2];
    push_name(&mut al1, "run");
    push_section(&mut comp, 6, &al1);
    push_section(&mut comp, 8, &[1, 0x00, 0x00, 2, 0, 0]);
    let mut exp = vec![1, 0x00];
    push_name(&mut exp, "run");
    exp.extend_from_slice(&[0x01, 1, 0x00]);
    push_section(&mut comp, 11, &exp);

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_multi_sandbox_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let comp_path = dir.join(format!("multi_sb.{}sm", "wa"));
    fs::write(&comp_path, &comp).expect("write multi-instance sandbox component");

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
    .expect("run smith build multi_sb --emit staticlib");
    assert!(
        build_out.status.success(),
        "smith build multi_sb --emit staticlib failed: {}",
        String::from_utf8_lossy(&build_out.stderr)
    );

    let archive_path = dir.join("libmulti_sb.a");
    let header_path = dir.join("multi_sb.h");
    assert!(archive_path.is_file());
    assert!(header_path.is_file());

    let driver_c = r#"
#include "multi_sb.h"
#include <stdio.h>

#define CHECK(cond, msg) do { if (!(cond)) { fprintf(stderr, "FAIL: %s\n", msg); return 1; } } while (0)

int main(void) {
    multi_sb_config cfg = { .initial_fuel = 100, .max_memory_pages = 3, .enable_fuel = 1 };
    multi_sb_instance* inst = multi_sb_new_with_config(NULL, NULL, &cfg);
    CHECK(inst != NULL, "multi_sb_new_with_config");

    int32_t out = 0;
    // Call crosses facade -> worker: fuel = 1 (facade) + 1 (worker) + 11 (loop) = 13 -> 87 left.
    CHECK(multi_sb_call_run(inst, 10, 1, &out) == SMITH_AOT_OK && out == 1, "run(10, 1) -> 1");
    CHECK(multi_sb_remaining_fuel(inst) == 87, "shared fuel across instances == 87");

    // Grow 2 -> 3 succeeds; grow 3 -> 4 refused by shared max_memory_pages cap!
    CHECK(multi_sb_call_run(inst, 5, 1, &out) == SMITH_AOT_OK && out == 2, "run(5, 1) -> 2");
    CHECK(multi_sb_call_run(inst, 5, 1, &out) == SMITH_AOT_OK && out == -1, "child memory capped at 3");

    // Exhaust fuel inside child worker instance -> propagates SMITH_AOT_ERR_OUT_OF_FUEL to host.
    CHECK(multi_sb_call_run(inst, 1000, 0, &out) == SMITH_AOT_ERR_OUT_OF_FUEL, "child out-of-fuel propagated");
    CHECK(multi_sb_last_error(inst) == SMITH_AOT_ERR_OUT_OF_FUEL, "last_error == OUT_OF_FUEL");
    CHECK(multi_sb_remaining_fuel(inst) == 0, "remaining_fuel == 0");

    // Refuel and verify clean recovery + runtime cap update.
    multi_sb_set_fuel(inst, 500);
    multi_sb_set_max_memory_pages(inst, 4);
    CHECK(multi_sb_call_run(inst, 5, 1, &out) == SMITH_AOT_OK && out == 3, "recovered and grew to 4");

    multi_sb_free(inst);
    printf("MULTI_SANDBOX_OK\n");
    return 0;
}
"#;

    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("driver");
    fs::write(&driver_path, driver_c).expect("write multi_sb driver.c");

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
    .expect("compile C multi_sb driver with cc");
    assert!(
        cc_out.status.success(),
        "cc link failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&cc_out.stdout),
        String::from_utf8_lossy(&cc_out.stderr)
    );

    let run_out = crate::clock::output_within(&mut Command::new(&exe_path), true)
        .expect("run linked C multi_sb driver");
    let _ = fs::remove_dir_all(&dir);
    assert!(
        run_out.status.success(),
        "C multi_sb driver failed (exit {:?}):\nstdout: {}\nstderr: {}",
        run_out.status.code(),
        String::from_utf8_lossy(&run_out.stdout),
        String::from_utf8_lossy(&run_out.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_out.stdout).trim(),
        "MULTI_SANDBOX_OK"
    );
}

fn bytecode_embed_smith_source_direct_staticlib() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_direct_src_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let smith_bin = env!("CARGO_BIN_EXE_smith");

    // 1. Core `.smith` program (`fn main()`) -> `--emit staticlib --symbol-prefix`
    let core_src = br#"
use std.console (Console, print)

fn main() <Console> {
  print("hello from direct smith")
}
"#;
    let core_smith = dir.join("greet.smith");
    fs::write(&core_smith, core_src).expect("write greet.smith");

    let core_archive = dir.join("libgreet_out.a");
    let core_header = dir.join("greet_out.h");
    let core_build = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&core_smith)
            .arg("--emit")
            .arg("staticlib")
            .arg("--symbol-prefix")
            .arg("greet_mod")
            .arg("-o")
            .arg(&core_archive),
        true,
    )
    .expect("run smith build greet.smith --emit staticlib");
    assert!(
        core_build.status.success(),
        "direct core .smith staticlib failed: {}",
        String::from_utf8_lossy(&core_build.stderr)
    );
    assert!(core_archive.is_file(), "missing libgreet_out.a");
    assert!(core_header.is_file(), "missing greet_out.h");
    let core_header_text = fs::read_to_string(&core_header).expect("read greet_out.h");
    assert!(core_header_text.contains("greet_mod_new_with_hosts"));
    assert!(core_header_text.contains("greet_mod_call_main"));

    let core_driver_c = r#"
#include "greet_out.h"
#include <stdio.h>
#include <string.h>

typedef struct {
    char buf[128];
    size_t len;
} capture_t;

static int32_t host_print(
    void* user_ctx,
    greet_mod_instance* inst,
    int32_t stream,
    int32_t ptr,
    int32_t len
) {
    (void)stream;
    capture_t* cap = (capture_t*)user_ctx;
    uint8_t* mem = greet_mod_memory_data(inst);
    size_t mlen = greet_mod_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) {
        return SMITH_AOT_ERR_TRAP;
    }
    if (cap->len + (size_t)len < sizeof(cap->buf)) {
        memcpy(cap->buf + cap->len, mem + ptr, (size_t)len);
        cap->len += (size_t)len;
        cap->buf[cap->len] = '\0';
    }
    return SMITH_AOT_OK;
}

int main(void) {
    capture_t cap = {0};
    greet_mod_hosts hosts = { .console_print = host_print };
    greet_mod_instance* inst = greet_mod_new_with_hosts(&hosts, &cap);
    if (!inst) return 1;
    if (greet_mod_call_main(inst) != SMITH_AOT_OK) return 2;
    greet_mod_free(inst);
    if (strcmp(cap.buf, "hello from direct smith\n") != 0) {
        fprintf(stderr, "unexpected output: [%s]\n", cap.buf);
        return 3;
    }
    printf("DIRECT_CORE_OK\n");
    return 0;
}
"#;
    let core_driver = dir.join("core_driver.c");
    let core_exe = dir.join("core_driver");
    fs::write(&core_driver, core_driver_c).expect("write core_driver.c");
    let cc_core = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-I")
            .arg(&dir)
            .arg(&core_driver)
            .arg(&core_archive)
            .arg("-o")
            .arg(&core_exe),
        true,
    )
    .expect("compile core_driver.c");
    assert!(
        cc_core.status.success(),
        "cc core_driver failed:\n{}",
        String::from_utf8_lossy(&cc_core.stderr)
    );
    let run_core = crate::clock::output_within(&mut Command::new(&core_exe), true)
        .expect("run core_driver");
    assert!(
        run_core.status.success(),
        "core_driver failed: {}",
        String::from_utf8_lossy(&run_core.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_core.stdout).trim(),
        "DIRECT_CORE_OK"
    );

    // 2. Component `.smith` program (`effect` + `pub fn`) -> `--emit staticlib --symbol-prefix`
    let comp_src = br#"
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
    let comp_smith = dir.join("ui_direct.smith");
    fs::write(&comp_smith, comp_src).expect("write ui_direct.smith");

    let comp_archive = dir.join("libui_direct.a");
    let comp_header = dir.join("ui_direct.h");
    let comp_build = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&comp_smith)
            .arg("--emit")
            .arg("staticlib")
            .arg("--symbol-prefix")
            .arg("custom_ui")
            .arg("-o")
            .arg(&comp_archive),
        true,
    )
    .expect("run smith build ui_direct.smith --emit staticlib");
    assert!(
        comp_build.status.success(),
        "direct component .smith staticlib failed: {}",
        String::from_utf8_lossy(&comp_build.stderr)
    );
    assert!(comp_archive.is_file(), "missing libui_direct.a");
    assert!(comp_header.is_file(), "missing ui_direct.h");

    let comp_driver_c = r#"
#include "ui_direct.h"
#include <stdio.h>
#include <string.h>

static int32_t host_measure(
    void* user_ctx,
    custom_ui_instance* inst,
    int32_t ptr,
    int32_t len,
    int64_t* out_0
) {
    (void)user_ctx;
    uint8_t* mem = custom_ui_memory_data(inst);
    size_t mlen = custom_ui_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) {
        return SMITH_AOT_ERR_TRAP;
    }
    *out_0 = (int64_t)len * 4;
    return SMITH_AOT_OK;
}

int main(void) {
    custom_ui_hosts hosts = { .ui_measure = host_measure };
    custom_ui_instance* inst = custom_ui_new_with_hosts(&hosts, NULL);
    if (!inst) return 1;
    const char* msg = "hello world";
    int32_t len = (int32_t)strlen(msg);
    int32_t ptr = 0;
    if (custom_ui_call_cabi_realloc(inst, 0, 0, 1, len, &ptr) != SMITH_AOT_OK) return 2;
    memcpy(custom_ui_memory_data(inst) + ptr, msg, (size_t)len);
    int64_t w = 0;
    if (custom_ui_call_width(inst, ptr, len, &w) != SMITH_AOT_OK) return 3;
    custom_ui_free(inst);
    if (w != 54) {
        fprintf(stderr, "expected 54, got %lld\n", (long long)w);
        return 4;
    }
    printf("DIRECT_COMP_OK\n");
    return 0;
}
"#;
    let comp_driver = dir.join("comp_driver.c");
    let comp_exe = dir.join("comp_driver");
    fs::write(&comp_driver, comp_driver_c).expect("write comp_driver.c");
    let cc_comp = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-I")
            .arg(&dir)
            .arg(&comp_driver)
            .arg(&comp_archive)
            .arg("-o")
            .arg(&comp_exe),
        true,
    )
    .expect("compile comp_driver.c");
    assert!(
        cc_comp.status.success(),
        "cc comp_driver failed:\n{}",
        String::from_utf8_lossy(&cc_comp.stderr)
    );
    let run_comp = crate::clock::output_within(&mut Command::new(&comp_exe), true)
        .expect("run comp_driver");
    assert!(
        run_comp.status.success(),
        "comp_driver failed: {}",
        String::from_utf8_lossy(&run_comp.stderr)
    );
    assert_eq!(
        String::from_utf8_lossy(&run_comp.stdout).trim(),
        "DIRECT_COMP_OK"
    );

    // 3. Cross-target direct `.smith` -> `--emit staticlib --target <t>`
    for (idx, target) in Target::ALL
        .iter()
        .copied()
        .filter(|t| t.supports_staticlib())
        .enumerate()
    {
        let out_a = dir.join(format!("libcross_{idx}.a"));
        let cross_out = crate::clock::output_within(
            Command::new(smith_bin)
                .arg("build")
                .arg(&core_smith)
                .arg("--emit")
                .arg("staticlib")
                .arg("--target")
                .arg(target.name())
                .arg("-o")
                .arg(&out_a),
            true,
        )
        .expect("run cross-target direct staticlib");
        assert!(
            cross_out.status.success(),
            "cross-target {} failed: {}",
            target.name(),
            String::from_utf8_lossy(&cross_out.stderr)
        );
        let bytes = fs::read(&out_a).expect("read cross archive");
        assert!(bytes.starts_with(b"!<arch>\n"), "expected POSIX archive");
    }

    // 4. Reject non-native bytecode targets with `--emit staticlib` and explain why.
    for bad_target in Target::ALL
        .iter()
        .copied()
        .filter(|t| !t.is_machine_code())
    {
        let bad = crate::clock::output_within(
            Command::new(smith_bin)
                .arg("build")
                .arg(&core_smith)
                .arg("--target")
                .arg(bad_target.name())
                .arg("--emit")
                .arg("staticlib"),
            true,
        )
        .expect("run smith build with bytecode target and --emit staticlib");
        assert!(!bad.status.success());
        let stderr = String::from_utf8_lossy(&bad.stderr);
        assert!(
            stderr.contains("--target") && stderr.contains("--emit staticlib"),
            "unexpected error for {}: {}",
            bad_target.name(),
            stderr
        );
    }

    // 5. Reject `--symbol-prefix` without `--emit staticlib`.
    let bad_prefix = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&core_smith)
            .arg("--symbol-prefix")
            .arg("foo"),
        true,
    )
    .expect("run smith build with --symbol-prefix without --emit staticlib");
    assert!(!bad_prefix.status.success());
    let stderr = String::from_utf8_lossy(&bad_prefix.stderr);
    assert!(
        stderr.contains("--symbol-prefix"),
        "unexpected error: {stderr}"
    );

    let _ = fs::remove_dir_all(&dir);
}

#[derive(Debug, PartialEq)]
enum JsonVal {
    Null,
    Bool(bool),
    Int(i64),
    Str(String),
    Arr(Vec<JsonVal>),
    Obj(Vec<(String, JsonVal)>),
}

impl JsonVal {
    fn as_obj(&self) -> &[(String, JsonVal)] {
        match self {
            JsonVal::Obj(entries) => entries,
            other => panic!("expected JSON object, got {other:?}"),
        }
    }

    fn get(&self, key: &str) -> &JsonVal {
        self.as_obj()
            .iter()
            .find(|(k, _)| k == key)
            .map(|(_, v)| v)
            .unwrap_or_else(|| panic!("missing JSON key `{key}`"))
    }

    fn as_str(&self) -> &str {
        match self {
            JsonVal::Str(s) => s,
            other => panic!("expected JSON string, got {other:?}"),
        }
    }

    fn as_i64(&self) -> i64 {
        match self {
            JsonVal::Int(n) => *n,
            other => panic!("expected JSON integer, got {other:?}"),
        }
    }

    fn as_arr(&self) -> &[JsonVal] {
        match self {
            JsonVal::Arr(items) => items,
            other => panic!("expected JSON array, got {other:?}"),
        }
    }
}

struct JsonParser<'a> {
    bytes: &'a [u8],
    pos: usize,
}

impl<'a> JsonParser<'a> {
    fn parse(input: &'a str) -> JsonVal {
        let mut p = Self {
            bytes: input.as_bytes(),
            pos: 0,
        };
        let v = p.parse_value();
        p.skip_ws();
        assert_eq!(
            p.pos,
            p.bytes.len(),
            "trailing bytes in JSON at offset {}",
            p.pos
        );
        v
    }

    fn skip_ws(&mut self) {
        while self.pos < self.bytes.len()
            && matches!(self.bytes[self.pos], b' ' | b'\n' | b'\r' | b'\t')
        {
            self.pos += 1;
        }
    }

    fn peek(&self) -> u8 {
        self.bytes[self.pos]
    }

    fn expect(&mut self, b: u8) {
        assert_eq!(
            self.bytes[self.pos], b,
            "expected `{}` at offset {}",
            b as char, self.pos
        );
        self.pos += 1;
    }

    fn parse_value(&mut self) -> JsonVal {
        self.skip_ws();
        match self.peek() {
            b'{' => self.parse_obj(),
            b'[' => self.parse_arr(),
            b'"' => JsonVal::Str(self.parse_str()),
            b't' => {
                assert!(self.bytes[self.pos..].starts_with(b"true"));
                self.pos += 4;
                JsonVal::Bool(true)
            }
            b'f' => {
                assert!(self.bytes[self.pos..].starts_with(b"false"));
                self.pos += 5;
                JsonVal::Bool(false)
            }
            b'n' => {
                assert!(self.bytes[self.pos..].starts_with(b"null"));
                self.pos += 4;
                JsonVal::Null
            }
            b'-' | b'0'..=b'9' => JsonVal::Int(self.parse_int()),
            other => panic!("unexpected JSON byte `{}` at {}", other as char, self.pos),
        }
    }

    fn parse_obj(&mut self) -> JsonVal {
        self.expect(b'{');
        self.skip_ws();
        let mut entries = Vec::new();
        if self.peek() == b'}' {
            self.pos += 1;
            return JsonVal::Obj(entries);
        }
        loop {
            self.skip_ws();
            let k = self.parse_str();
            self.skip_ws();
            self.expect(b':');
            let v = self.parse_value();
            entries.push((k, v));
            self.skip_ws();
            if self.peek() == b',' {
                self.pos += 1;
            } else {
                self.expect(b'}');
                break;
            }
        }
        JsonVal::Obj(entries)
    }

    fn parse_arr(&mut self) -> JsonVal {
        self.expect(b'[');
        self.skip_ws();
        let mut items = Vec::new();
        if self.peek() == b']' {
            self.pos += 1;
            return JsonVal::Arr(items);
        }
        loop {
            items.push(self.parse_value());
            self.skip_ws();
            if self.peek() == b',' {
                self.pos += 1;
            } else {
                self.expect(b']');
                break;
            }
        }
        JsonVal::Arr(items)
    }

    fn parse_str(&mut self) -> String {
        self.expect(b'"');
        let mut out = String::new();
        while self.pos < self.bytes.len() {
            let b = self.bytes[self.pos];
            self.pos += 1;
            if b == b'"' {
                return out;
            }
            if b == b'\\' {
                let esc = self.bytes[self.pos];
                self.pos += 1;
                match esc {
                    b'"' => out.push('"'),
                    b'\\' => out.push('\\'),
                    b'/' => out.push('/'),
                    b'b' => out.push('\x08'),
                    b'f' => out.push('\x0c'),
                    b'n' => out.push('\n'),
                    b'r' => out.push('\r'),
                    b't' => out.push('\t'),
                    b'u' => {
                        let hex = std::str::from_utf8(&self.bytes[self.pos..self.pos + 4])
                            .expect("utf8 hex");
                        let code = u32::from_str_radix(hex, 16).expect("hex");
                        self.pos += 4;
                        out.push(char::from_u32(code).expect("unicode scalar"));
                    }
                    other => panic!("unexpected JSON escape `\\{}`", other as char),
                }
            } else {
                out.push(b as char);
            }
        }
        panic!("unterminated JSON string");
    }

    fn parse_int(&mut self) -> i64 {
        let start = self.pos;
        if self.bytes[self.pos] == b'-' {
            self.pos += 1;
        }
        while self.pos < self.bytes.len() && self.bytes[self.pos].is_ascii_digit() {
            self.pos += 1;
        }
        let s = std::str::from_utf8(&self.bytes[start..self.pos]).expect("utf8 int");
        s.parse::<i64>().expect("valid i64")
    }
}

/// Verifies that every symbol, config field, error code, host callback field
/// (in exact struct order), and export signature in `abi_json` matches the
/// corresponding C declarations in `header`.
fn assert_abi_json_matches_header(abi_json: &str, header: &str, expected_kind: &str) -> JsonVal {
    let manifest = JsonParser::parse(abi_json);
    assert_eq!(manifest.get("schema_version").as_i64(), 1);
    assert_eq!(manifest.get("kind").as_str(), expected_kind);

    let prefix = manifest.get("prefix").as_str();
    let inst_type = manifest.get("instance_type").as_str();
    assert_eq!(inst_type, format!("{prefix}_instance"));
    assert!(
        header.contains(&format!("typedef struct {inst_type} {inst_type};")),
        "header missing instance typedef `{inst_type}`"
    );

    // Error codes
    let errs = manifest.get("error_codes");
    assert_eq!(errs.get("SMITH_AOT_OK").as_i64(), i64::from(SMITH_AOT_OK));
    assert_eq!(
        errs.get("SMITH_AOT_ERR_TRAP").as_i64(),
        i64::from(SMITH_AOT_ERR_TRAP)
    );
    assert_eq!(
        errs.get("SMITH_AOT_ERR_OOM").as_i64(),
        i64::from(SMITH_AOT_ERR_OOM)
    );
    assert_eq!(
        errs.get("SMITH_AOT_ERR_OUT_OF_FUEL").as_i64(),
        i64::from(SMITH_AOT_ERR_OUT_OF_FUEL)
    );
    for (name, val) in errs.as_obj() {
        assert!(
            header.contains(&format!("#define {name} {}", val.as_i64())),
            "header missing error define {name}"
        );
    }

    // Config struct
    let cfg = manifest.get("config_struct");
    let cfg_name = cfg.get("c_name").as_str();
    assert_eq!(cfg_name, format!("{prefix}_config"));
    assert!(header.contains(&format!("typedef struct {cfg_name} {{")));
    let mut cfg_pos = header
        .find(&format!("typedef struct {cfg_name} {{"))
        .expect("config struct in header");
    for field in cfg.get("fields").as_arr() {
        let decl = format!(
            "{} {};",
            field.get("c_type").as_str(),
            field.get("name").as_str()
        );
        let rel = header[cfg_pos..]
            .find(&decl)
            .unwrap_or_else(|| panic!("missing config field `{decl}` in order"));
        cfg_pos += rel + decl.len();
    }

    // Lifecycle & helper symbols
    let syms = manifest.get("symbols");
    assert_eq!(syms.as_obj().len(), 13);
    for (key, val) in syms.as_obj() {
        let sym = val.as_str();
        assert_eq!(sym, format!("{prefix}_{key}"));
        assert!(
            header.contains(&format!("{sym}(")),
            "header missing lifecycle symbol `{sym}`"
        );
    }

    // Hosts struct
    match manifest.get("hosts_struct") {
        JsonVal::Null => {
            assert!(
                header.contains("int _reserved;"),
                "header should have `_reserved` when hosts_struct is null"
            );
        }
        hosts => {
            let hosts_name = hosts.get("c_name").as_str();
            assert_eq!(hosts_name, format!("{prefix}_hosts"));
            let mut hpos = header
                .find(&format!("typedef struct {hosts_name} {{"))
                .expect("hosts struct in header");
            for (expected_slot, field) in hosts.get("fields").as_arr().iter().enumerate() {
                assert_eq!(field.get("slot").as_i64(), expected_slot as i64);
                assert_eq!(field.get("offset").as_i64(), (expected_slot * 8) as i64);
                let mut sig = format!(
                    "{} (*{})(",
                    field.get("return_c_type").as_str(),
                    field.get("c_name").as_str()
                );
                let mut first = true;
                for p in field.get("params").as_arr() {
                    if !first {
                        sig.push_str(", ");
                    }
                    first = false;
                    sig.push_str(&format!(
                        "{} {}",
                        p.get("c_type").as_str(),
                        p.get("name").as_str()
                    ));
                }
                for out_p in field.get("out_params").as_arr() {
                    if !first {
                        sig.push_str(", ");
                    }
                    first = false;
                    sig.push_str(&format!(
                        "{} {}",
                        out_p.get("c_type").as_str(),
                        out_p.get("name").as_str()
                    ));
                }
                sig.push_str(");");
                let rel = header[hpos..]
                    .find(&sig)
                    .unwrap_or_else(|| panic!("header missing host callback `{sig}` in order"));
                hpos += rel + sig.len();
            }
        }
    }

    // Exported functions
    let mut epos = 0usize;
    for exp in manifest.get("exports").as_arr() {
        let mut sig = format!(
            "{} {}(",
            exp.get("return_c_type").as_str(),
            exp.get("c_name").as_str()
        );
        let mut first = true;
        for p in exp.get("params").as_arr() {
            if !first {
                sig.push_str(", ");
            }
            first = false;
            sig.push_str(&format!(
                "{} {}",
                p.get("c_type").as_str(),
                p.get("name").as_str()
            ));
        }
        for out_p in exp.get("out_params").as_arr() {
            if !first {
                sig.push_str(", ");
            }
            first = false;
            sig.push_str(&format!(
                "{} {}",
                out_p.get("c_type").as_str(),
                out_p.get("name").as_str()
            ));
        }
        sig.push_str(");");
        let rel = header[epos..]
            .find(&sig)
            .unwrap_or_else(|| panic!("header missing export `{sig}` in order"));
        epos += rel + sig.len();
    }

    manifest
}

fn bytecode_embed_abi_json_manifest() {
    // 1. Core module with no host imports (`hosts_struct: null`) and multi-value exports.
    let rich = lower_embeddable(
        &rich_embed_module(),
        &EmbedOptions {
            prefix: "rich_mod".to_string(),
        },
    )
    .expect("lower_embeddable rich");
    let rich_json_a = rich.abi_json();
    let rich_json_b = rich.abi_json();
    assert_eq!(rich_json_a, rich_json_b, "abi_json must be deterministic");
    let rich_manifest = assert_abi_json_matches_header(&rich_json_a, &rich.c_header(), "core");
    assert_eq!(rich_manifest.get("hosts_struct"), &JsonVal::Null);
    let multi_ret = rich_manifest
        .get("exports")
        .as_arr()
        .iter()
        .find(|e| e.get(concat!("wa", "sm_name")).as_str() == "multi_ret")
        .expect("multi_ret export");
    assert_eq!(multi_ret.get("out_params").as_arr().len(), 2);

    // 2. Core module with host imports + exports.
    let hosted = lower_embeddable(
        &host_callback_module(),
        &EmbedOptions {
            prefix: "hosted_mod".to_string(),
        },
    )
    .expect("lower_embeddable hosted");
    let hosted_json = hosted.abi_json();
    let hosted_manifest =
        assert_abi_json_matches_header(&hosted_json, &hosted.c_header(), "core");
    let host_fields = hosted_manifest
        .get("hosts_struct")
        .get("fields")
        .as_arr();
    assert!(
        !host_fields.is_empty(),
        "expected non-empty host fields for host_callback_module"
    );
}

fn bytecode_embed_cli_abi_json_manifest() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_embed_abi_json_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");
    let smith_bin = env!("CARGO_BIN_EXE_smith");

    // 1. Core `.smith` program with host imports (`Console`) -> `--emit staticlib --emit-abi-json`.
    let core_src = br#"
use std.console (Console, print)

fn main() <Console> {
  print("abi json core")
}
"#;
    let core_smith = dir.join("core_app.smith");
    fs::write(&core_smith, core_src).expect("write core_app.smith");

    let core_archive = dir.join("libcore_out.a");
    let core_header = dir.join("core_out.h");
    let core_abi = dir.join("core_out.abi.json");

    // Without `--emit-abi-json`, no `.abi.json` file is emitted.
    let no_abi_build = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&core_smith)
            .arg("--emit")
            .arg("staticlib")
            .arg("-o")
            .arg(&core_archive),
        true,
    )
    .expect("run smith build without --emit-abi-json");
    assert!(
        no_abi_build.status.success(),
        "staticlib build failed: {}",
        String::from_utf8_lossy(&no_abi_build.stderr)
    );
    assert!(core_archive.is_file());
    assert!(core_header.is_file());
    assert!(
        !core_abi.exists(),
        ".abi.json must not be emitted without --emit-abi-json"
    );

    // With `--emit-abi-json` and `--symbol-prefix`, emit `<name>.abi.json` beside `<name>.h`.
    let core_build = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&core_smith)
            .arg("--emit")
            .arg("staticlib")
            .arg("--symbol-prefix")
            .arg("landing")
            .arg("--emit-abi-json")
            .arg("-o")
            .arg(&core_archive),
        true,
    )
    .expect("run smith build core --emit staticlib --emit-abi-json");
    assert!(
        core_build.status.success(),
        "core --emit-abi-json build failed: {}",
        String::from_utf8_lossy(&core_build.stderr)
    );
    assert!(core_abi.is_file(), "missing core_out.abi.json");
    let core_header_text = fs::read_to_string(&core_header).expect("read core_out.h");
    let core_abi_text = fs::read_to_string(&core_abi).expect("read core_out.abi.json");
    let core_manifest =
        assert_abi_json_matches_header(&core_abi_text, &core_header_text, "core");
    assert_eq!(core_manifest.get("prefix").as_str(), "landing");
    let core_hosts = core_manifest.get("hosts_struct").get("fields").as_arr();
    assert!(
        core_hosts
            .iter()
            .any(|f| f.get("c_name").as_str() == "console_print"),
        "expected console_print in core hosts_struct"
    );
    assert!(
        core_manifest
            .get("exports")
            .as_arr()
            .iter()
            .any(|e| e.get("c_name").as_str() == "landing_call_main"),
        "expected landing_call_main in core exports"
    );

    // 2. Component `.smith` program with host effects + `pub fn` exports -> `--emit staticlib --emit-abi-json`.
    let comp_src = br#"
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
    let comp_smith = dir.join("ui_comp.smith");
    fs::write(&comp_smith, comp_src).expect("write ui_comp.smith");

    let comp_build = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&comp_smith)
            .arg("--emit")
            .arg("staticlib")
            .arg("--emit-abi-json")
            .arg("-o")
            .arg(&dir),
        true,
    )
    .expect("run smith build component --emit staticlib --emit-abi-json");
    assert!(
        comp_build.status.success(),
        "component --emit-abi-json build failed: {}",
        String::from_utf8_lossy(&comp_build.stderr)
    );
    let comp_header = dir.join("ui_comp.h");
    let comp_abi = dir.join("ui_comp.abi.json");
    assert!(comp_header.is_file(), "missing ui_comp.h");
    assert!(comp_abi.is_file(), "missing ui_comp.abi.json");
    let comp_header_text = fs::read_to_string(&comp_header).expect("read ui_comp.h");
    let comp_abi_text = fs::read_to_string(&comp_abi).expect("read ui_comp.abi.json");
    let comp_manifest =
        assert_abi_json_matches_header(&comp_abi_text, &comp_header_text, "component");
    assert_eq!(comp_manifest.get("prefix").as_str(), "ui_comp");
    let comp_hosts = comp_manifest.get("hosts_struct").get("fields").as_arr();
    assert!(
        comp_hosts
            .iter()
            .any(|f| f.get("c_name").as_str() == "ui_measure"),
        "expected ui_measure in component hosts_struct"
    );
    let comp_exports = comp_manifest.get("exports").as_arr();
    assert!(
        comp_exports
            .iter()
            .any(|e| e.get("c_name").as_str() == "ui_comp_call_width"),
        "expected ui_comp_call_width in component exports"
    );
    assert!(
        comp_exports
            .iter()
            .any(|e| e.get("c_name").as_str() == "ui_comp_call_cabi_realloc"),
        "expected ui_comp_call_cabi_realloc in component exports"
    );

    // 3. Reject `--emit-abi-json` without `--emit staticlib`.
    let bad = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&core_smith)
            .arg("--emit-abi-json"),
        true,
    )
    .expect("run smith build with --emit-abi-json without --emit staticlib");
    assert!(!bad.status.success());
    let stderr = String::from_utf8_lossy(&bad.stderr);
    assert!(
        stderr.contains("--emit-abi-json") && stderr.contains("--emit staticlib"),
        "unexpected error: {stderr}"
    );

    let _ = fs::remove_dir_all(&dir);
}

/// Returns the total byte size of executable code sections (`SHF_ALLOC | SHF_EXECINSTR`
/// in ELF64, or `__TEXT,__text` in 64-bit Mach-O) for an object file, executable,
/// or single-member static archive.
fn code_section_bytes(bytes: &[u8]) -> usize {
    let slice = if bytes.starts_with(b"!<arch>\n") {
        // Locate the first object member inside the POSIX archive.
        let mut pos = 8usize;
        let mut found = None;
        while pos + 60 <= bytes.len() {
            let size_str = std::str::from_utf8(&bytes[pos + 48..pos + 58])
                .expect("ar member size")
                .trim();
            let member_size: usize = size_str.parse().expect("parse ar member size");
            let payload_start = pos + 60;
            let payload_end = payload_start + member_size;
            let payload = &bytes[payload_start..payload_end];
            if payload.starts_with(b"\x7fELF")
                || payload.starts_with(&0xfeed_facfu32.to_le_bytes())
            {
                found = Some(payload);
                break;
            }
            pos = payload_end + (member_size & 1);
        }
        found.expect("object member in static archive")
    } else {
        bytes
    };

    if slice.starts_with(b"\x7fELF") {
        let e_shoff = u64::from_le_bytes(slice[40..48].try_into().unwrap()) as usize;
        let e_shentsize = u16::from_le_bytes([slice[58], slice[59]]) as usize;
        let e_shnum_raw = u16::from_le_bytes([slice[60], slice[61]]) as usize;
        let e_shnum = if e_shnum_raw == 0 {
            u64::from_le_bytes(slice[e_shoff + 32..e_shoff + 40].try_into().unwrap()) as usize
        } else {
            e_shnum_raw
        };
        let mut total = 0usize;
        for i in 0..e_shnum {
            let off = e_shoff + i * e_shentsize;
            let sh_type = u32::from_le_bytes(slice[off + 4..off + 8].try_into().unwrap());
            let sh_flags = u64::from_le_bytes(slice[off + 8..off + 16].try_into().unwrap());
            let sh_size = u64::from_le_bytes(slice[off + 32..off + 40].try_into().unwrap());
            // SHT_PROGBITS (1) with SHF_ALLOC | SHF_EXECINSTR (0x6)
            if sh_type == 1 && (sh_flags & 0x6) == 0x6 {
                total += sh_size as usize;
            }
        }
        total
    } else if slice.starts_with(&0xfeed_facfu32.to_le_bytes()) {
        let ncmds = u32::from_le_bytes(slice[16..20].try_into().unwrap()) as usize;
        let mut off = 32usize;
        let mut total = 0usize;
        for _ in 0..ncmds {
            let cmd = u32::from_le_bytes(slice[off..off + 4].try_into().unwrap());
            let cmdsize = u32::from_le_bytes(slice[off + 4..off + 8].try_into().unwrap()) as usize;
            if cmd == 0x19 {
                // LC_SEGMENT_64
                let nsects =
                    u32::from_le_bytes(slice[off + 64..off + 68].try_into().unwrap()) as usize;
                let mut sec_off = off + 72;
                for _ in 0..nsects {
                    let sectname = &slice[sec_off..sec_off + 16];
                    let segname = &slice[sec_off + 16..sec_off + 32];
                    if sectname.starts_with(b"__text\0") && segname.starts_with(b"__TEXT\0") {
                        let sz = u64::from_le_bytes(
                            slice[sec_off + 40..sec_off + 48].try_into().unwrap(),
                        );
                        total += sz as usize;
                    }
                    sec_off += 80;
                }
            }
            off += cmdsize;
        }
        total
    } else {
        panic!("unsupported binary format");
    }
}

fn bytecode_embed_staticlib_comdat_dedup() {
    let Some(host) = Target::host() else {
        return;
    };
    if !host.supports_staticlib() {
        return;
    }

    let dir = std::env::temp_dir().join(format!(
        "smith_staticlib_comdat_dedup_{}",
        std::process::id()
    ));
    let _ = fs::remove_dir_all(&dir);
    fs::create_dir_all(&dir).expect("create temp dir");

    let smith_bin = env!("CARGO_BIN_EXE_smith");

    // Two distinct Smith modules that both use `std.json` and `std.html` with
    // distinct types, strings (different lengths to verify linear-memory offset
    // isolation), and outputs.
    let mod_a_src = br#"
use std.console (Console, print)
use std.json (encode)
use std.html (render, div, h1, p, text)

struct ItemA {
  title: str
  count: i64
}

fn main() <Console, Alloc> {
  j = encode(ItemA(title: "Alpha", count: 7))
  h = render() {
    div(class: "card-a") {
      h1 { text("Module Alpha") }
      p { text(j) }
    }
  }
  print("{h}")
}
"#;
    let mod_b_src = br#"
use std.console (Console, print)
use std.json (encode)
use std.html (render, div, h1, p, text)

struct ItemB {
  label: str
  score: i64
}

fn main() <Console, Alloc> {
  j = encode(ItemB(label: "Beta-long-string-for-different-offset", score: 42))
  h = render() {
    div(class: "card-b") {
      h1 { text("Module Beta") }
      p { text(j) }
    }
  }
  print("{h}")
}
"#;

    let mod_a_smith = dir.join("mod_a.smith");
    let mod_b_smith = dir.join("mod_b.smith");
    fs::write(&mod_a_smith, mod_a_src).expect("write mod_a.smith");
    fs::write(&mod_b_smith, mod_b_src).expect("write mod_b.smith");

    let archive_a = dir.join("libmod_a.a");
    let archive_b = dir.join("libmod_b.a");

    for (src, prefix, out) in [
        (&mod_a_smith, "mod_a", &archive_a),
        (&mod_b_smith, "mod_b", &archive_b),
    ] {
        let build = crate::clock::output_within(
            Command::new(smith_bin)
                .arg("build")
                .arg(src)
                .arg("--emit")
                .arg("staticlib")
                .arg("--symbol-prefix")
                .arg(prefix)
                .arg("-o")
                .arg(out),
            true,
        )
        .expect("run smith build --emit staticlib");
        assert!(
            build.status.success(),
            "staticlib build failed for {prefix}: {}",
            String::from_utf8_lossy(&build.stderr)
        );
    }

    let driver_c = r#"
#include "mod_a.h"
#include "mod_b.h"
#include <stdio.h>
#include <string.h>

typedef struct {
    char buf[4096];
    size_t len;
} capture_t;

static int32_t print_a(void* user_ctx, mod_a_instance* inst, int32_t s, int32_t ptr, int32_t len) {
    (void)s;
    capture_t* cap = (capture_t*)user_ctx;
    uint8_t* mem = mod_a_memory_data(inst);
    size_t mlen = mod_a_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) return SMITH_AOT_ERR_TRAP;
    if (cap->len + (size_t)len < sizeof(cap->buf)) {
        memcpy(cap->buf + cap->len, mem + ptr, (size_t)len);
        cap->len += (size_t)len;
        cap->buf[cap->len] = '\0';
    }
    return SMITH_AOT_OK;
}

static int32_t print_b(void* user_ctx, mod_b_instance* inst, int32_t s, int32_t ptr, int32_t len) {
    (void)s;
    capture_t* cap = (capture_t*)user_ctx;
    uint8_t* mem = mod_b_memory_data(inst);
    size_t mlen = mod_b_memory_len(inst);
    if (!mem || ptr < 0 || len < 0 || (size_t)ptr + (size_t)len > mlen) return SMITH_AOT_ERR_TRAP;
    if (cap->len + (size_t)len < sizeof(cap->buf)) {
        memcpy(cap->buf + cap->len, mem + ptr, (size_t)len);
        cap->len += (size_t)len;
        cap->buf[cap->len] = '\0';
    }
    return SMITH_AOT_OK;
}

int main(void) {
    capture_t ca = {0};
    capture_t cb = {0};
    mod_a_hosts ha = { .console_print = print_a };
    mod_b_hosts hb = { .console_print = print_b };
    mod_a_instance* ia = mod_a_new_with_hosts(&ha, &ca);
    mod_b_instance* ib = mod_b_new_with_hosts(&hb, &cb);
    if (!ia || !ib) return 1;
    if (mod_a_call_main(ia) != SMITH_AOT_OK) return 2;
    if (mod_b_call_main(ib) != SMITH_AOT_OK) return 3;
    printf("A:%sB:%s", ca.buf, cb.buf);
    mod_a_free(ia);
    mod_b_free(ib);
    return 0;
}
"#;
    let driver_path = dir.join("driver.c");
    let exe_path = dir.join("combined");
    fs::write(&driver_path, driver_c).expect("write driver.c");

    let cc = crate::clock::output_within(
        Command::new("cc")
            .arg("-std=c11")
            .arg("-O2")
            .arg("-I")
            .arg(&dir)
            .arg(&driver_path)
            .arg(&archive_a)
            .arg(&archive_b)
            .arg("-o")
            .arg(&exe_path),
        true,
    )
    .expect("link combined C host with both staticlibs");
    assert!(
        cc.status.success(),
        "cc link failed: {}",
        String::from_utf8_lossy(&cc.stderr)
    );

    let run =
        crate::clock::output_within(&mut Command::new(&exe_path), true).expect("run combined");
    assert!(
        run.status.success(),
        "combined executable failed: {}",
        String::from_utf8_lossy(&run.stderr)
    );
    let stdout = String::from_utf8_lossy(&run.stdout);
    let expected = concat!(
        "A:<div class=\"card-a\"><h1>Module Alpha</h1><p>{&quot;title&quot;:&quot;Alpha&quot;,&quot;count&quot;:7}</p></div>\n",
        "B:<div class=\"card-b\"><h1>Module Beta</h1><p>{&quot;label&quot;:&quot;Beta-long-string-for-different-offset&quot;,&quot;score&quot;:42}</p></div>\n",
    );
    assert_eq!(stdout, expected, "unexpected combined output");

    // Verify real linker deduplication: linked executable's code section must
    // be significantly smaller than the sum of the two staticlibs' code sections.
    let bytes_a = fs::read(&archive_a).expect("read libmod_a.a");
    let bytes_b = fs::read(&archive_b).expect("read libmod_b.a");
    let bytes_exe = fs::read(&exe_path).expect("read combined");
    let text_a = code_section_bytes(&bytes_a);
    let text_b = code_section_bytes(&bytes_b);
    let text_exe = code_section_bytes(&bytes_exe);
    let sum_ab = text_a + text_b;
    assert!(
        text_exe < sum_ab * 90 / 100,
        "expected COMDAT deduplication across staticlibs: linked .text ({text_exe}) should be significantly smaller than libmod_a ({text_a}) + libmod_b ({text_b}) = {sum_ab}"
    );

    let _ = fs::remove_dir_all(&dir);
}
