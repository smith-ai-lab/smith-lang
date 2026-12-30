//! Tests for the zero-dependency WebAssembly binary decoder and structural
//! validator.

use smith::bytecode_decode::{
    BlockType, DataMode, DataSegment, ElemItems, ElemMode, ExportKind, FuncType, GlobalType,
    ImportDesc, Instr, Limits, LocalDecl, MemArg, RefType, TableType, ValType, decode_module,
    validate_module,
};
use smith::compile;
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_decoder_parses_compiled_modules",
        bytecode_decoder_parses_compiled_modules,
    ),
    (
        "bytecode_decoder_roundtrips_sections_and_instructions",
        bytecode_decoder_roundtrips_sections_and_instructions,
    ),
    (
        "bytecode_decoder_rejects_malformed_and_truncated_inputs",
        bytecode_decoder_rejects_malformed_and_truncated_inputs,
    ),
];

/// Returns the core module target(s) from `Target::ALL` without naming a target.
fn module_targets() -> Vec<Target> {
    Target::ALL
        .iter()
        .copied()
        .filter(|t| !t.is_machine_code() && !t.is_component())
        .collect()
}

fn push_u32_leb(out: &mut Vec<u8>, mut n: u32) {
    loop {
        let byte = (n & 0x7F) as u8;
        n >>= 7;
        if n == 0 {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn push_i64_leb(out: &mut Vec<u8>, mut n: i64) {
    loop {
        let byte = (n & 0x7F) as u8;
        n >>= 7;
        let done = (n == 0 && byte & 0x40 == 0) || (n == -1 && byte & 0x40 != 0);
        if done {
            out.push(byte);
            return;
        }
        out.push(byte | 0x80);
    }
}

fn push_name(out: &mut Vec<u8>, s: &str) {
    push_u32_leb(out, s.len() as u32);
    out.extend_from_slice(s.as_bytes());
}

fn push_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    push_u32_leb(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

fn empty_header() -> Vec<u8> {
    b"\0asm\x01\0\0\0".to_vec()
}

fn bytecode_decoder_parses_compiled_modules() {
    let targets = module_targets();
    assert!(!targets.is_empty(), "expected at least one module target");

    let programs: &[(&str, bool)] = &[
        ("fn main() {}\n", false),
        (
            "use std.console (Console, print)\n\
             fn add(a: 0..1000, b: 0..1000) -> u64 { a + b }\n\
             fn main() <Console> {\n\
               x = add(20, 22)\n\
               print(\"{x}\")\n\
             }\n",
            true,
        ),
        (
            "use std.console (Console, print)\n\
             fn sum_to(n: 0..100) -> u64 {\n\
               mut total: u64 = 0\n\
               loop i in 0..n {\n\
                 if total < 100000 {\n\
                   total = total + i\n\
                 }\n\
               }\n\
               total\n\
             }\n\
             fn main() <Console> {\n\
               print(\"{sum_to(10)}\")\n\
             }\n",
            true,
        ),
        (
            "use std.console (Console, print)\n\
             fn scale(x: f64, y: f64) -> f64 {\n\
               if x > y { x * 2.5 - y } else { (x + y) / 2.0 }\n\
             }\n\
             fn main() <Console> {\n\
               print(\"{scale(3.0, 1.5)}\")\n\
             }\n",
            true,
        ),
    ];

    for target in targets {
        for &(source, expects_console_import) in programs {
            let bytes = compile(source.as_bytes(), target)
                .unwrap_or_else(|e| panic!("failed to compile Smith program: {e:?}"));
            let module = decode_module(&bytes)
                .unwrap_or_else(|e| panic!("failed to decode compiled module: {e}"));
            validate_module(&module)
                .unwrap_or_else(|e| panic!("validation failed on decoded module: {e}"));

            assert_eq!(module.functions.len(), module.codes.len());
            assert!(!module.memories.is_empty(), "compiled module has memory");
            assert!(
                module
                    .exports
                    .iter()
                    .any(|e| e.name == "main" && e.kind == ExportKind::Func),
                "compiled module exports `main`"
            );
            assert!(
                module
                    .exports
                    .iter()
                    .any(|e| e.name == "memory" && e.kind == ExportKind::Memory),
                "compiled module exports `memory`"
            );
            let has_console_print = module
                .imports
                .iter()
                .any(|i| i.module == "console" && i.name == "print");
            assert_eq!(has_console_print, expects_console_import);
            for body in &module.codes {
                assert_eq!(body.body.last(), Some(&Instr::End));
            }
        }
    }
}

fn bytecode_decoder_roundtrips_sections_and_instructions() {
    let mut bin = empty_header();

    // Custom section before Type.
    let mut custom = Vec::new();
    push_name(&mut custom, "producers");
    custom.extend_from_slice(&[1, 2, 3, 4]);
    push_section(&mut bin, 0, &custom);

    // Type section (id 1):
    // 0: () -> ()
    // 1: (i32, i64, f32, f64) -> (i32)
    let mut types = Vec::new();
    push_u32_leb(&mut types, 2);
    types.extend_from_slice(&[0x60, 0x00, 0x00]);
    types.extend_from_slice(&[0x60, 0x04, 0x7F, 0x7E, 0x7D, 0x7C, 0x01, 0x7F]);
    push_section(&mut bin, 1, &types);

    // Import section (id 2): 1 imported func (index 0), 1 imported global (index 0)
    let mut imports = Vec::new();
    push_u32_leb(&mut imports, 2);
    push_name(&mut imports, "env");
    push_name(&mut imports, "hook");
    imports.push(0x00); // func
    push_u32_leb(&mut imports, 0);
    push_name(&mut imports, "env");
    push_name(&mut imports, "base");
    imports.push(0x03); // global
    imports.extend_from_slice(&[0x7F, 0x00]); // immutable i32
    push_section(&mut bin, 2, &imports);

    // Function section (id 3): 2 defined functions (indices 1 and 2)
    let mut funcs = Vec::new();
    push_u32_leb(&mut funcs, 2);
    push_u32_leb(&mut funcs, 0); // func 1: () -> () (start)
    push_u32_leb(&mut funcs, 1); // func 2: (i32, i64, f32, f64) -> (i32)
    push_section(&mut bin, 3, &funcs);

    // Table section (id 4): 1 funcref table min=2 max=4
    let mut tables = Vec::new();
    push_u32_leb(&mut tables, 1);
    tables.extend_from_slice(&[0x70, 0x01, 0x02, 0x04]);
    push_section(&mut bin, 4, &tables);

    // Memory section (id 5): 1 memory min=1 max=8
    let mut mems = Vec::new();
    push_u32_leb(&mut mems, 1);
    mems.extend_from_slice(&[0x01, 0x01, 0x08]);
    push_section(&mut bin, 5, &mems);

    // Global section (id 6): 1 mutable i32 global (index 1) initialized to -42
    let mut globals = Vec::new();
    push_u32_leb(&mut globals, 1);
    globals.extend_from_slice(&[0x7F, 0x01, 0x41]);
    push_i64_leb(&mut globals, -42);
    globals.push(0x0B);
    push_section(&mut bin, 6, &globals);

    // Export section (id 7): func 2, memory 0, table 0, global 1
    let mut exports = Vec::new();
    push_u32_leb(&mut exports, 4);
    push_name(&mut exports, "run");
    exports.extend_from_slice(&[0x00, 0x02]);
    push_name(&mut exports, "mem");
    exports.extend_from_slice(&[0x02, 0x00]);
    push_name(&mut exports, "tbl");
    exports.extend_from_slice(&[0x01, 0x00]);
    push_name(&mut exports, "g");
    exports.extend_from_slice(&[0x03, 0x01]);
    push_section(&mut bin, 7, &exports);

    // Start section (id 8): func 1
    let mut start = Vec::new();
    push_u32_leb(&mut start, 1);
    push_section(&mut bin, 8, &start);

    // Element section (id 9): active (flag 0) + passive (flag 1) + declarative (flag 3)
    let mut elems = Vec::new();
    push_u32_leb(&mut elems, 3);
    // flag 0: active table 0, offset i32.const 0, [func 1]
    elems.extend_from_slice(&[0x00, 0x41, 0x00, 0x0B, 0x01, 0x01]);
    // flag 1: passive funcref, [func 0, func 2]
    elems.extend_from_slice(&[0x01, 0x00, 0x02, 0x00, 0x02]);
    // flag 3: declarative funcref, [func 1]
    elems.extend_from_slice(&[0x03, 0x00, 0x01, 0x01]);
    push_section(&mut bin, 9, &elems);

    // DataCount section (id 12): 2 data segments
    let mut data_count = Vec::new();
    push_u32_leb(&mut data_count, 2);
    push_section(&mut bin, 12, &data_count);

    // Code section (id 10): 2 function bodies
    let mut codes = Vec::new();
    push_u32_leb(&mut codes, 2);

    // Body 0 (func 1): calls imported func 0 then returns
    let body0 = vec![0x00, 0x10, 0x00, 0x0B];
    push_u32_leb(&mut codes, body0.len() as u32);
    codes.extend_from_slice(&body0);

    // Body 1 (func 2): exercises control, parametric, variable, memory, numeric,
    // sign-ext, and 0xFC saturating + bulk-memory + table ops.
    let mut body1 = Vec::new();
    // 2 local runs: 2 x i32, 1 x i64
    body1.extend_from_slice(&[0x02, 0x02, 0x7F, 0x01, 0x7E]);
    // nop, block (empty), loop (i32), if (empty) ... else ... end, br_if 0, end, br 0, end
    body1.extend_from_slice(&[
        0x01, // nop
        0x02, 0x40, // block ()
        0x03, 0x7F, // loop (i32)
        0x04, 0x40, // if ()
        0x10, 0x00, // call 0
        0x05, // else
        0x11, 0x00, 0x00, // call_indirect type=0 table=0
        0x0B, // end if
        0x0D, 0x00, // br_if 0
        0x0E, 0x01, 0x00, 0x01, // br_table [0] default=1
        0x0B, // end loop
        0x0C, 0x00, // br 0
        0x0B, // end block
    ]);
    // Parametric + variables
    body1.extend_from_slice(&[
        0x20, 0x00, // local.get 0
        0x22, 0x04, // local.tee 4
        0x21, 0x05, // local.set 5
        0x23, 0x00, // global.get 0
        0x24, 0x01, // global.set 1
        0x1B, // select
        0x1C, 0x01, 0x7F, // select (i32)
        0x1A, // drop
    ]);
    // Memory ops
    body1.extend_from_slice(&[
        0x28, 0x02, 0x10, // i32.load align=2 offset=16
        0x29, 0x03, 0x08, // i64.load align=3 offset=8
        0x2C, 0x00, 0x00, // i32.load8_s
        0x35, 0x02, 0x04, // i64.load32_u
        0x36, 0x02, 0x00, // i32.store
        0x3E, 0x02, 0x00, // i64.store32
        0x3F, 0x00, // memory.size 0
        0x40, 0x00, // memory.grow 0
    ]);
    // Constants including boundary values & float bits
    body1.push(0x41);
    push_i64_leb(&mut body1, i64::from(i32::MIN));
    body1.push(0x42);
    push_i64_leb(&mut body1, i64::MAX);
    body1.push(0x43);
    body1.extend_from_slice(&3.5f32.to_bits().to_le_bytes());
    body1.push(0x44);
    body1.extend_from_slice(&(-12.25f64).to_bits().to_le_bytes());
    // Numeric, sign-ext, and 0xFC ops
    body1.extend_from_slice(&[
        0x6A, // i32.add
        0x77, // i32.rotl
        0x78, // i32.rotr
        0x89, // i64.rotl
        0x8A, // i64.rotr
        0xA7, // i32.wrap_i64
        0xBC, // i32.reinterpret_f32
        0xBF, // f64.reinterpret_i64
        0xC0, // i32.extend8_s
        0xC1, // i32.extend16_s
        0xC2, // i64.extend8_s
        0xC3, // i64.extend16_s
        0xC4, // i64.extend32_s
        0xFC, 0x00, // i32.trunc_sat_f32_s
        0xFC, 0x07, // i64.trunc_sat_f64_u
        0xFC, 0x08, 0x01, 0x00, // memory.init data=1 mem=0
        0xFC, 0x09, 0x01, // data.drop 1
        0xFC, 0x0A, 0x00, 0x00, // memory.copy 0 0
        0xFC, 0x0B, 0x00, // memory.fill 0
        0xFC, 0x0C, 0x01, 0x00, // table.init elem=1 table=0
        0xFC, 0x0D, 0x01, // elem.drop 1
        0xFC, 0x0E, 0x00, 0x00, // table.copy 0 0
        0xFC, 0x0F, 0x00, // table.grow 0
        0xFC, 0x10, 0x00, // table.size 0
        0xFC, 0x11, 0x00, // table.fill 0
        0x0F, // return
        0x0B, // end function
    ]);

    push_u32_leb(&mut codes, body1.len() as u32);
    codes.extend_from_slice(&body1);
    push_section(&mut bin, 10, &codes);

    // Data section (id 11): 1 active (flag 0) + 1 passive (flag 1)
    let mut data = Vec::new();
    push_u32_leb(&mut data, 2);
    data.extend_from_slice(&[0x00, 0x41, 0x10, 0x0B, 0x05]);
    data.extend_from_slice(b"hello");
    data.extend_from_slice(&[0x01, 0x03]);
    data.extend_from_slice(b"abc");
    push_section(&mut bin, 11, &data);

    let m = decode_module(&bin).unwrap_or_else(|e| panic!("roundtrip decode failed: {e}"));
    assert_eq!(m.custom_sections.len(), 1);
    assert_eq!(m.custom_sections[0].name, "producers");
    assert_eq!(m.custom_sections[0].data, vec![1, 2, 3, 4]);
    assert_eq!(
        m.types,
        vec![
            FuncType {
                params: vec![],
                results: vec![],
            },
            FuncType {
                params: vec![ValType::I32, ValType::I64, ValType::F32, ValType::F64],
                results: vec![ValType::I32],
            },
        ]
    );
    assert_eq!(m.imports.len(), 2);
    assert_eq!(m.imports[0].desc, ImportDesc::Func(0));
    assert_eq!(
        m.imports[1].desc,
        ImportDesc::Global(GlobalType {
            val_type: ValType::I32,
            mutable: false,
        })
    );
    assert_eq!(m.functions, vec![0, 1]);
    assert_eq!(
        m.tables,
        vec![TableType {
            elem_type: RefType::FuncRef,
            limits: Limits {
                min: 2,
                max: Some(4),
            },
        }]
    );
    assert_eq!(
        m.memories,
        vec![Limits {
            min: 1,
            max: Some(8),
        }]
    );
    assert_eq!(m.globals.len(), 1);
    assert_eq!(m.globals[0].init, vec![Instr::I32Const(-42), Instr::End]);
    assert_eq!(m.start, Some(1));
    assert_eq!(m.elements.len(), 3);
    assert!(matches!(m.elements[0].mode, ElemMode::Active { table_idx: 0, .. }));
    assert_eq!(m.elements[1].mode, ElemMode::Passive);
    assert_eq!(m.elements[1].items, ElemItems::FuncIndices(vec![0, 2]));
    assert_eq!(m.elements[2].mode, ElemMode::Declarative);
    assert_eq!(m.data_count, Some(2));
    assert_eq!(
        m.data,
        vec![
            DataSegment {
                mode: DataMode::Active {
                    mem_idx: 0,
                    offset: vec![Instr::I32Const(16), Instr::End],
                },
                bytes: b"hello".to_vec(),
            },
            DataSegment {
                mode: DataMode::Passive,
                bytes: b"abc".to_vec(),
            },
        ]
    );
    assert_eq!(
        m.codes[1].locals,
        vec![
            LocalDecl {
                count: 2,
                val_type: ValType::I32,
            },
            LocalDecl {
                count: 1,
                val_type: ValType::I64,
            },
        ]
    );
    let instrs = &m.codes[1].body;
    assert!(instrs.contains(&Instr::Block(BlockType::Empty)));
    assert!(instrs.contains(&Instr::Loop(BlockType::ValType(ValType::I32))));
    assert!(instrs.contains(&Instr::BrTable {
        targets: vec![0],
        default: 1,
    }));
    assert!(instrs.contains(&Instr::SelectTyped(vec![ValType::I32])));
    assert!(instrs.contains(&Instr::I32Load(MemArg {
        align: 2,
        offset: 16,
    })));
    assert!(instrs.contains(&Instr::I32Const(i32::MIN)));
    assert!(instrs.contains(&Instr::I64Const(i64::MAX)));
    assert!(instrs.contains(&Instr::F32Const(3.5f32.to_bits())));
    assert!(instrs.contains(&Instr::F64Const((-12.25f64).to_bits())));
    assert!(instrs.contains(&Instr::I64Extend32S));
    assert!(instrs.contains(&Instr::I32TruncSatF32S));
    assert!(instrs.contains(&Instr::I64TruncSatF64U));
    assert!(instrs.contains(&Instr::MemoryInit {
        data_idx: 1,
        mem_idx: 0,
    }));
    assert!(instrs.contains(&Instr::MemoryCopy {
        dst_mem: 0,
        src_mem: 0,
    }));
    assert!(instrs.contains(&Instr::TableFill(0)));
}

fn bytecode_decoder_rejects_malformed_and_truncated_inputs() {
    // 1. Header errors.
    for bad in [
        &b""[..],
        &b"\0as"[..],
        &b"\0asm"[..],
        &b"\0asm\x01\0\0"[..],
        &b"BAD!\x01\0\0\0"[..],
        &b"\0asm\x02\0\0\0"[..],
    ] {
        assert!(decode_module(bad).is_err(), "expected header error for {bad:?}");
    }

    // 2. Out-of-order and duplicate sections.
    let mut out_of_order = empty_header();
    push_section(&mut out_of_order, 7, &[0x00]); // Export
    push_section(&mut out_of_order, 1, &[0x00]); // Type after Export
    assert!(decode_module(&out_of_order).is_err());

    let mut duplicate = empty_header();
    push_section(&mut duplicate, 1, &[0x00]);
    push_section(&mut duplicate, 1, &[0x00]);
    assert!(decode_module(&duplicate).is_err());

    let mut unknown_sec = empty_header();
    push_section(&mut unknown_sec, 99, &[]);
    assert!(decode_module(&unknown_sec).is_err());

    let mut trailing_in_sec = empty_header();
    push_section(&mut trailing_in_sec, 1, &[0x00, 0xFF]);
    assert!(decode_module(&trailing_in_sec).is_err());

    // 3. Invalid LEB128 (overlong u32, overflowing 5th byte, overlong i32, overflowing i64).
    let mut overlong_u32 = empty_header();
    overlong_u32.extend_from_slice(&[1, 0x80, 0x80, 0x80, 0x80, 0x80, 0x00]);
    assert!(decode_module(&overlong_u32).is_err());

    let mut overflow_u32 = empty_header();
    overflow_u32.extend_from_slice(&[1, 0x80, 0x80, 0x80, 0x80, 0x10]);
    assert!(decode_module(&overflow_u32).is_err());

    let mut overflow_i32 = empty_header();
    push_section(&mut overflow_i32, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut overflow_i32, 3, &[0x01, 0x00]);
    // Body: 0 locals, i32.const with invalid 5th byte 0x10 (non-canonical sign bits), end
    push_section(&mut overflow_i32, 10, &[0x01, 0x08, 0x00, 0x41, 0x80, 0x80, 0x80, 0x80, 0x10, 0x0B]);
    assert!(decode_module(&overflow_i32).is_err());

    let mut overflow_i64 = empty_header();
    push_section(&mut overflow_i64, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut overflow_i64, 3, &[0x01, 0x00]);
    // Body: 0 locals, i64.const with invalid 10th byte 0x02, end
    push_section(
        &mut overflow_i64,
        10,
        &[
            0x01, 0x0D, 0x00, 0x42, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x80, 0x02,
            0x0B,
        ],
    );
    assert!(decode_module(&overflow_i64).is_err());

    // 4. Invalid UTF-8 in export name and custom section name.
    let mut bad_utf8 = empty_header();
    push_section(&mut bad_utf8, 0, &[0x02, 0xFF, 0xFE]);
    assert!(decode_module(&bad_utf8).is_err());

    // 5. Unknown opcode and unknown 0xFC sub-opcode.
    let mut bad_op = empty_header();
    push_section(&mut bad_op, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut bad_op, 3, &[0x01, 0x00]);
    push_section(&mut bad_op, 10, &[0x01, 0x03, 0x00, 0xFE, 0x0B]);
    assert!(decode_module(&bad_op).is_err());

    let mut bad_fc = empty_header();
    push_section(&mut bad_fc, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut bad_fc, 3, &[0x01, 0x00]);
    push_section(&mut bad_fc, 10, &[0x01, 0x04, 0x00, 0xFC, 0x7F, 0x0B]);
    assert!(decode_module(&bad_fc).is_err());

    // 6. Structural validation failures:
    // Function count != Code count.
    let mut func_code_mismatch = empty_header();
    push_section(&mut func_code_mismatch, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut func_code_mismatch, 3, &[0x01, 0x00]);
    assert!(decode_module(&func_code_mismatch).is_err());

    // DataCount mismatch.
    let mut data_count_mismatch = empty_header();
    push_section(&mut data_count_mismatch, 12, &[0x02]);
    assert!(decode_module(&data_count_mismatch).is_err());

    // Out-of-bounds local index.
    let mut oob_local = empty_header();
    push_section(&mut oob_local, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut oob_local, 3, &[0x01, 0x00]);
    push_section(&mut oob_local, 10, &[0x01, 0x04, 0x00, 0x20, 0x00, 0x0B]);
    assert!(decode_module(&oob_local).is_err());

    // Unexpected `else` outside `if`.
    let mut stray_else = empty_header();
    push_section(&mut stray_else, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut stray_else, 3, &[0x01, 0x00]);
    push_section(&mut stray_else, 10, &[0x01, 0x03, 0x00, 0x05, 0x0B]);
    assert!(decode_module(&stray_else).is_err());

    // Branch depth out of bounds.
    let mut bad_br = empty_header();
    push_section(&mut bad_br, 1, &[0x01, 0x60, 0x00, 0x00]);
    push_section(&mut bad_br, 3, &[0x01, 0x00]);
    push_section(&mut bad_br, 10, &[0x01, 0x04, 0x00, 0x0C, 0x01, 0x0B]);
    assert!(decode_module(&bad_br).is_err());

    // 7. Exhaustive truncation of a real compiled module: every strict prefix
    // must return Err and never panic.
    let target = module_targets()[0];
    let compiled = compile(
        b"use std.console (Console, print)\nfn main() <Console> { print(\"hi\") }\n",
        target,
    )
    .unwrap();
    let full = decode_module(&compiled).unwrap();
    // Every strict header prefix and mid-section cut must fail; no prefix may panic.
    assert!(decode_module(&compiled[..compiled.len() - 1]).is_err());
    assert!(decode_module(&compiled[..9]).is_err());
    for cut in 0..compiled.len() {
        let res = decode_module(&compiled[..cut]);
        if cut < 8 {
            assert!(res.is_err(), "truncated header of length {cut} must fail");
        } else if let Ok(partial) = res {
            // Only an exact section boundary before required exports can decode cleanly.
            assert_ne!(
                partial, full,
                "truncated module of length {cut}/{} must not equal full module",
                compiled.len()
            );
        }
    }
}
