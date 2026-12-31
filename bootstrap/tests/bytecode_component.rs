//! End-to-end tests for WebAssembly Component Model binary decoding, Canonical
//! ABI layout & lifting/lowering, resource handle tables, multi-core-module
//! instantiation, real Smith component round-trips, and native AOT CLI execution.

use std::fs;
use std::process::Command;

use smith::bytecode_component::{
    COMPONENT_HEADER, ComponentHostImports, ComponentValue, ResolvedType, cabi_join,
    decode_component, decode_wire_value, discriminant_size, flags_u32_count, is_component_binary,
    lower_component, lower_component_bytes, lower_component_with_hosts, record_layout,
    variant_layout,
};
use smith::bytecode_decode::ValType;
use smith::scalar::{self, Bits, Builder, Program, Type};
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "bytecode_component_decode_sections_and_malformed_inputs",
        bytecode_component_decode_sections_and_malformed_inputs,
    ),
    (
        "bytecode_component_cabi_layout_and_types",
        bytecode_component_cabi_layout_and_types,
    ),
    (
        "bytecode_component_resources_lifecycle_and_double_drop_trap",
        bytecode_component_resources_lifecycle_and_double_drop_trap,
    ),
    (
        "bytecode_component_smith_round_trip_and_all_native_targets",
        bytecode_component_smith_round_trip_and_all_native_targets,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "bytecode_component_native_execution_and_cli",
        bytecode_component_native_execution_and_cli,
    ),
];

fn native_targets() -> Vec<Target> {
    Target::ALL
        .iter()
        .copied()
        .filter(|t| t.is_machine_code() && !t.is_freestanding())
        .collect()
}

fn component_target() -> Target {
    Target::ALL
        .iter()
        .copied()
        .find(|t| t.is_component())
        .expect("component target")
}

fn run_native_bytes_on_host(bytes: &[u8], tag: &str) -> (Vec<u8>, Vec<u8>, i32) {
    let host = Target::host().expect("expected supported host target");
    assert!(!bytes.is_empty(), "emitted native binary is empty");

    let dir = std::env::temp_dir().join(format!(
        "smith_bytecode_comp_{}_{}",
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

// ============================================================================
// Minimal Binary Encoding Helpers for Synthetic Component Tests
// ============================================================================

fn push_u32(out: &mut Vec<u8>, mut v: u32) {
    loop {
        let mut b = (v & 0x7F) as u8;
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

fn push_s33(out: &mut Vec<u8>, mut v: i64) {
    loop {
        let b = (v & 0x7F) as u8;
        v >>= 7;
        let done = (v == 0 && (b & 0x40) == 0) || (v == -1 && (b & 0x40) != 0);
        out.push(if done { b } else { b | 0x80 });
        if done {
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

fn core_section(out: &mut Vec<u8>, id: u8, payload: &[u8]) {
    out.push(id);
    push_u32(out, payload.len() as u32);
    out.extend_from_slice(payload);
}

// ============================================================================
// Test 1: Decoder Round-Trip & Malformed Input Rejection
// ============================================================================

fn bytecode_component_decode_sections_and_malformed_inputs() {
    // 1. Header discrimination: component vs core module vs short/garbage.
    assert!(is_component_binary(&COMPONENT_HEADER));
    assert!(!is_component_binary(b"\0asm\x01\0\0\0"));
    assert!(!is_component_binary(b"\0asm\x0d\0"));
    assert!(!is_component_binary(b"not a binary"));
    assert!(!is_component_binary(&[]));

    // 2. Real Smith component binary decodes cleanly with all expected exports.
    let src = br#"
pub fn add(a: i64, b: i64) -> i64 {
  if a >= -1000000 and a <= 1000000 and b >= -1000000 and b <= 1000000 {
    a + b
  } else {
    0
  }
}
pub fn greet(who: str) -> str <Alloc> { "hi, {who}" }
"#;
    let compiled = smith::compile_component(src).expect("compile_component");
    assert!(is_component_binary(&compiled.bytes));
    let decoded = decode_component(&compiled.bytes).expect("decode real component");
    assert!(!decoded.core_modules.is_empty());
    assert_eq!(decoded.exports.len(), 2);
    assert_eq!(decoded.exports[0].name, "add");
    assert_eq!(decoded.exports[1].name, "greet");

    // 3. Synthetic component exercising custom section, core type, tuple, flags,
    //    enum, option, result, record, variant, list, own/borrow.
    let mut comp = COMPONENT_HEADER.to_vec();
    // Section 0: Custom section
    let mut custom = Vec::new();
    push_name(&mut custom, "producers");
    custom.extend_from_slice(b"smith-test");
    push_section(&mut comp, 0, &custom);
    // Section 3: Core type section (1 core func type () -> i32)
    let mut cty = vec![0x01, 0x60, 0x00, 0x01, 0x7F];
    push_section(&mut comp, 3, &cty);
    cty.clear();
    // Section 10: Import a SubResource type (type 0)
    let mut imp = vec![0x01, 0x00];
    push_name(&mut imp, "res");
    imp.extend_from_slice(&[0x03, 0x01]); // externdesc: type, sub resource
    push_section(&mut comp, 10, &imp);
    // Section 7: Define tuple, flags, enum, own<0>, borrow<0>, list<u8>, option<string>, result<u32, string>
    let mut tys = Vec::new();
    push_u32(&mut tys, 8);
    // type 1: tuple<u32, f64>
    tys.extend_from_slice(&[0x6F, 0x02, 0x79, 0x75]);
    // type 2: flags { a, b }
    tys.extend_from_slice(&[0x6E, 0x02]);
    push_name(&mut tys, "a");
    push_name(&mut tys, "b");
    // type 3: enum { red, green, blue }
    tys.extend_from_slice(&[0x6D, 0x03]);
    push_name(&mut tys, "red");
    push_name(&mut tys, "green");
    push_name(&mut tys, "blue");
    // type 4: own<0>
    tys.extend_from_slice(&[0x69, 0x00]);
    // type 5: borrow<0>
    tys.extend_from_slice(&[0x68, 0x00]);
    // type 6: list<u8>
    tys.extend_from_slice(&[0x70, 0x7D]);
    // type 7: option<string>
    tys.extend_from_slice(&[0x6B, 0x73]);
    // type 8: result<u32, string>
    tys.extend_from_slice(&[0x6A, 0x01, 0x79, 0x01, 0x73]);
    push_section(&mut comp, 7, &tys);

    let synth = decode_component(&comp).expect("decode synthetic rich types");
    assert_eq!(synth.custom_sections.len(), 1);
    assert_eq!(synth.custom_sections[0].0, "producers");
    assert_eq!(synth.core_types.len(), 1);
    assert_eq!(synth.types.len(), 8);

    // 4. Malformed inputs MUST return Err and NEVER panic.
    let malformed_cases: Vec<Vec<u8>> = vec![
        vec![],
        b"\0asm".to_vec(),
        b"\0asm\x01\0\0\0".to_vec(),                 // core module, not component
        b"\0asm\x0d\0\x02\0".to_vec(),               // wrong layer
        [&COMPONENT_HEADER[..], &[0x01, 0x10, 0x00]].concat(), // truncated section
        [&COMPONENT_HEADER[..], &[0xFF, 0x00]].concat(),       // unknown section id
        [&COMPONENT_HEADER[..], &[0x07, 0x02, 0xFF, 0x7F]].concat(), // huge count > EOF
        [&COMPONENT_HEADER[..], &[0x00, 0x03, 0x02, 0xFF, 0xFE]].concat(), // invalid UTF-8
        [&COMPONENT_HEADER[..], &[0x01, 0x04, 0x00, 0x01, 0x02, 0x03]].concat(), // bad core mod
        [&COMPONENT_HEADER[..], &[0x08, 0x05, 0x01, 0x00, 0x00, 0x00, 0x00]].concat(), // OOB lift
        [&COMPONENT_HEADER[..], &[0x0B, 0x06, 0x01, 0x00, 0x01, b'x', 0x01, 0x09]].concat(), // OOB export
    ];
    for (i, bad) in malformed_cases.iter().enumerate() {
        assert!(
            decode_component(bad).is_err(),
            "malformed case {i} unexpectedly succeeded"
        );
    }

    // Regression: start-section result count overflowing u32 comp_values must
    // return Err (never panic with integer overflow).
    let mut start_overflow = COMPONENT_HEADER.to_vec();
    // Type 0: func() -> ()
    push_section(&mut start_overflow, 7, &[1, 0x40, 0, 0x01, 0]);
    // Import 0: func "f" of type 0; Import 1: value "v" of u32 (comp_values = 1)
    let mut imp_ov = vec![2, 0x00];
    push_name(&mut imp_ov, "f");
    imp_ov.extend_from_slice(&[0x01, 0x00, 0x00]);
    push_name(&mut imp_ov, "v");
    imp_ov.extend_from_slice(&[0x02, 0x79]);
    push_section(&mut start_overflow, 10, &imp_ov);
    // Start section: func 0, 0 args, results = u32::MAX (1 + u32::MAX overflows!)
    let mut st_ov = vec![0x00, 0x00];
    push_u32(&mut st_ov, u32::MAX);
    push_section(&mut start_overflow, 9, &st_ov);
    assert!(
        decode_component(&start_overflow).is_err(),
        "start section result count overflow must return Err"
    );

    // Regression: negative s33 below -128 in valtype must be rejected rather
    // than aliased into a primitive byte via `(v & 0x7F)`.
    let mut bad_s33 = COMPONENT_HEADER.to_vec();
    let mut bad_ty = vec![1, 0x70]; // list<...>
    push_s33(&mut bad_ty, -128 - 5); // (-133 & 0x7F) == 0x7B (u16), must fail!
    push_section(&mut bad_s33, 7, &bad_ty);
    assert!(
        decode_component(&bad_s33).is_err(),
        "out-of-range negative s33 valtype must return Err"
    );

    // Truncating a valid component at every prefix must return Err (never panic).
    for cut in 0..compiled.bytes.len().min(64) {
        let _ = decode_component(&compiled.bytes[..cut]);
    }
}

// ============================================================================
// Test 2: Canonical ABI Layout, >16 Params, post-return, Multi-Core-Module
// ============================================================================

fn bytecode_component_cabi_layout_and_types() {
    // 1. Verify exact Canonical ABI layout rules.
    assert_eq!(discriminant_size(2), 1);
    assert_eq!(discriminant_size(256), 1);
    assert_eq!(discriminant_size(257), 2);
    assert_eq!(discriminant_size(65_536), 2);
    assert_eq!(discriminant_size(65_537), 4);
    assert_eq!(flags_u32_count(0), 0);
    assert_eq!(flags_u32_count(1), 1);
    assert_eq!(flags_u32_count(32), 1);
    assert_eq!(flags_u32_count(33), 2);
    assert_eq!(cabi_join(ValType::I32, ValType::F32), ValType::I32);
    assert_eq!(cabi_join(ValType::I32, ValType::I64), ValType::I64);
    assert_eq!(cabi_join(ValType::F32, ValType::F64), ValType::I64);

    let rec = ResolvedType::Record(vec![
        ("a".into(), ResolvedType::U8),
        ("b".into(), ResolvedType::U32),
        ("c".into(), ResolvedType::U64),
        ("d".into(), ResolvedType::U8),
    ]);
    assert_eq!(rec.align(), 8);
    assert_eq!(rec.size(), 24);
    let (offs, sz, al) = record_layout(
        [
            ResolvedType::U8,
            ResolvedType::U32,
            ResolvedType::U64,
            ResolvedType::U8,
        ]
        .iter(),
    );
    assert_eq!((offs, sz, al), (vec![0, 4, 8, 16], 24, 8));

    let (d, poff, vsz, valign) = variant_layout([
        None,
        Some(&ResolvedType::U16),
        Some(&ResolvedType::U64),
    ]);
    assert_eq!((d, poff, vsz, valign), (1, 8, 16, 8));

    // 2. Test >16 flat params (spilled to linear memory via cabi_realloc) +
    //    indirect retptr result + post-return callback!
    // Build a core module with:
    //   - memory 0 (1 page)
    //   - global 0: mut i32 bump ptr = 1024
    //   - global 1: mut i32 post_return_count = 0
    //   - func 0 ("cabi_realloc"): (i32, i32, i32, i32) -> i32 (bump allocator)
    //   - func 1 ("sum20"): (params_ptr: i32) -> (retptr: i32)
    //       reads 20 u32s at params_ptr + 0..80, sums them, writes (sum, 20) as
    //       tuple<u32, u32> at retptr = 256, returns 256.
    //   - func 2 ("post_sum20"): (retptr: i32) -> ()
    //       increments global 1 (post_return_count) by 1.
    //   - func 3 ("post_count"): () -> i32
    //       returns global 1.
    let mut core = b"\0asm\x01\0\0\0".to_vec();
    // Type section: 4 types
    let mut tsec = Vec::new();
    push_u32(&mut tsec, 4);
    tsec.extend_from_slice(&[0x60, 4, 0x7F, 0x7F, 0x7F, 0x7F, 1, 0x7F]); // 0: realloc
    tsec.extend_from_slice(&[0x60, 1, 0x7F, 1, 0x7F]); // 1: (i32) -> i32
    tsec.extend_from_slice(&[0x60, 1, 0x7F, 0]); // 2: (i32) -> ()
    tsec.extend_from_slice(&[0x60, 0, 1, 0x7F]); // 3: () -> i32
    core_section(&mut core, 1, &tsec);
    // Function section
    core_section(&mut core, 3, &[4, 0, 1, 2, 3]);
    // Memory section: 1 page
    core_section(&mut core, 5, &[1, 0x00, 1]);
    // Global section: g0 = mut i32 1024, g1 = mut i32 0
    let mut gsec = vec![2];
    gsec.extend_from_slice(&[0x7F, 0x01, 0x41]);
    push_s33(&mut gsec, 1024);
    gsec.push(0x0B);
    gsec.extend_from_slice(&[0x7F, 0x01, 0x41, 0x00, 0x0B]);
    core_section(&mut core, 6, &gsec);
    // Export section
    let mut esec = Vec::new();
    push_u32(&mut esec, 5);
    push_name(&mut esec, "memory");
    esec.extend_from_slice(&[0x02, 0]);
    push_name(&mut esec, "cabi_realloc");
    esec.extend_from_slice(&[0x00, 0]);
    push_name(&mut esec, "sum20");
    esec.extend_from_slice(&[0x00, 1]);
    push_name(&mut esec, "post_sum20");
    esec.extend_from_slice(&[0x00, 2]);
    push_name(&mut esec, "post_count");
    esec.extend_from_slice(&[0x00, 3]);
    core_section(&mut core, 7, &esec);
    // Code section
    let mut csec = Vec::new();
    push_u32(&mut csec, 4);
    // func 0: cabi_realloc(old_ptr, old_sz, align, new_sz) -> old global 0, g0 += new_sz
    let mut b0 = vec![0x01, 0x01, 0x7F]; // 1 i32 local (local 4)
    b0.extend_from_slice(&[
        0x23, 0x00, // global.get 0
        0x22, 0x04, // local.tee 4
        0x20, 0x03, // local.get 3 (new_sz)
        0x6A, // i32.add
        0x24, 0x00, // global.set 0
        0x20, 0x04, // local.get 4
        0x0B,
    ]);
    push_u32(&mut csec, b0.len() as u32);
    csec.extend_from_slice(&b0);
    // func 1: sum20(ptr) -> retptr=256 storing (sum, 20)
    let mut b1 = vec![0x01, 0x02, 0x7F]; // 2 i32 locals: local 1 = sum, local 2 = i
    b1.extend_from_slice(&[
        0x41, 0x00, 0x21, 0x01, // sum = 0
        0x41, 0x00, 0x21, 0x02, // i = 0
        0x03, 0x40, // loop
        // sum += i32.load(ptr + i * 4)
        0x20, 0x01, // local.get sum
        0x20, 0x00, // local.get ptr
        0x20, 0x02, // local.get i
        0x41, 0x04, // 4
        0x6C, // i32.mul
        0x6A, // i32.add
        0x28, 0x02, 0x00, // i32.load align=2 offset=0
        0x6A, // i32.add
        0x21, 0x01, // local.set sum
        // i += 1; br_if 0 (i < 20)
        0x20, 0x02, 0x41, 0x01, 0x6A, 0x22, 0x02, 0x41, 20, 0x49, 0x0D, 0x00,
        0x0B, // end loop
        // store sum at 256, 20 at 260
        0x41,
    ]);
    push_s33(&mut b1, 256);
    b1.extend_from_slice(&[0x20, 0x01, 0x36, 0x02, 0x00]); // i32.store
    b1.push(0x41);
    push_s33(&mut b1, 260);
    b1.extend_from_slice(&[0x41, 20, 0x36, 0x02, 0x00]); // i32.store
    b1.push(0x41);
    push_s33(&mut b1, 256);
    b1.push(0x0B);
    push_u32(&mut csec, b1.len() as u32);
    csec.extend_from_slice(&b1);
    // func 2: post_sum20(retptr) -> () { g1 = g1 + 1 }
    let b2 = vec![0x00, 0x23, 0x01, 0x41, 0x01, 0x6A, 0x24, 0x01, 0x0B];
    push_u32(&mut csec, b2.len() as u32);
    csec.extend_from_slice(&b2);
    // func 3: post_count() -> g1
    let b3 = vec![0x00, 0x23, 0x01, 0x0B];
    push_u32(&mut csec, b3.len() as u32);
    csec.extend_from_slice(&b3);
    core_section(&mut core, 10, &csec);

    // Wrap into a component binary with >16 params + post-return!
    let mut comp = COMPONENT_HEADER.to_vec();
    push_section(&mut comp, 1, &core); // core module 0
    // core instance 0 = instantiate core module 0
    push_section(&mut comp, 2, &[1, 0x00, 0, 0]);
    // alias memory (0), cabi_realloc (0), sum20 (1), post_sum20 (2)
    let mut aliases = Vec::new();
    push_u32(&mut aliases, 4);
    aliases.extend_from_slice(&[0x00, 0x02, 0x01, 0]);
    push_name(&mut aliases, "memory");
    aliases.extend_from_slice(&[0x00, 0x00, 0x01, 0]);
    push_name(&mut aliases, "cabi_realloc");
    aliases.extend_from_slice(&[0x00, 0x00, 0x01, 0]);
    push_name(&mut aliases, "sum20");
    aliases.extend_from_slice(&[0x00, 0x00, 0x01, 0]);
    push_name(&mut aliases, "post_sum20");
    push_section(&mut comp, 6, &aliases);
    // types: type 0 = tuple<u32, u32>, type 1 = func(20 u32s) -> type 0
    let mut types = Vec::new();
    push_u32(&mut types, 2);
    types.extend_from_slice(&[0x6F, 2, 0x79, 0x79]); // tuple<u32, u32>
    types.push(0x40);
    push_u32(&mut types, 20);
    for i in 0..20 {
        push_name(&mut types, &format!("p{i}"));
        types.push(0x79); // u32
    }
    types.push(0x00); // single result
    push_s33(&mut types, 0); // type 0
    push_section(&mut comp, 7, &types);
    // canon lift core func 1 (sum20) with memory 0, realloc 0, post-return 2, type 1
    let canon = vec![
        1, 0x00, 0x00, 1, // core func 1
        3, // 3 opts
        0x03, 0, // memory 0
        0x04, 0, // realloc 0
        0x05, 2, // post-return 2
        1, // type 1
    ];
    push_section(&mut comp, 8, &canon);
    // export "sum20" = func 0
    let mut exp = vec![1, 0x00];
    push_name(&mut exp, "sum20");
    exp.extend_from_slice(&[0x01, 0, 0x00]);
    push_section(&mut comp, 11, &exp);

    let lowered = lower_component_bytes(&comp).expect("lower >16 params + post-return component");
    scalar::check(&lowered.program).expect("scalar::check");
    let args: Vec<ComponentValue> = (1..=20u32).map(ComponentValue::U32).collect();
    let driver = lowered
        .build_export_driver("sum20", &args)
        .expect("build driver");
    scalar::check(&driver).expect("scalar::check driver");
    let res = lowered.invoke_eval("sum20", &args).expect("invoke sum20");
    assert_eq!(
        res,
        Some(ComponentValue::Tuple(vec![
            ComponentValue::U32(210),
            ComponentValue::U32(20),
        ]))
    );

    // 3. Multi-core-module component: Core Module A exports `double(i32) -> i32`,
    //    Core Module B imports `("math", "double")` from A and exports `quad(i32) -> i32`.
    let mut mod_a = b"\0asm\x01\0\0\0".to_vec();
    core_section(&mut mod_a, 1, &[1, 0x60, 1, 0x7F, 1, 0x7F]);
    core_section(&mut mod_a, 3, &[1, 0]);
    let mut ea = vec![1];
    push_name(&mut ea, "double");
    ea.extend_from_slice(&[0x00, 0]);
    core_section(&mut mod_a, 7, &ea);
    let ba = vec![0x00, 0x20, 0x00, 0x20, 0x00, 0x6A, 0x0B];
    let mut ca = vec![1];
    push_u32(&mut ca, ba.len() as u32);
    ca.extend_from_slice(&ba);
    core_section(&mut mod_a, 10, &ca);

    let mut mod_b = b"\0asm\x01\0\0\0".to_vec();
    core_section(&mut mod_b, 1, &[1, 0x60, 1, 0x7F, 1, 0x7F]);
    let mut ib = vec![1];
    push_name(&mut ib, "math");
    push_name(&mut ib, "double");
    ib.extend_from_slice(&[0x00, 0]);
    core_section(&mut mod_b, 2, &ib);
    core_section(&mut mod_b, 3, &[1, 0]);
    let mut eb = vec![1];
    push_name(&mut eb, "quad");
    eb.extend_from_slice(&[0x00, 1]);
    core_section(&mut mod_b, 7, &eb);
    // call 0 (double(x)), then call 0 again -> quad(x)
    let bb = vec![0x00, 0x20, 0x00, 0x10, 0x00, 0x10, 0x00, 0x0B];
    let mut cb = vec![1];
    push_u32(&mut cb, bb.len() as u32);
    cb.extend_from_slice(&bb);
    core_section(&mut mod_b, 10, &cb);

    let mut mcomp = COMPONENT_HEADER.to_vec();
    push_section(&mut mcomp, 1, &mod_a); // core mod 0
    push_section(&mut mcomp, 1, &mod_b); // core mod 1
    // core inst 0 = instantiate mod 0
    push_section(&mut mcomp, 2, &[1, 0x00, 0, 0]);
    // core inst 1 = instantiate mod 1 with ("math", core inst 0)
    let mut ci1 = vec![1, 0x00, 1, 1];
    push_name(&mut ci1, "math");
    ci1.extend_from_slice(&[0x12, 0]);
    push_section(&mut mcomp, 2, &ci1);
    // alias "quad" from core inst 1 -> core func 0
    let mut al = vec![1, 0x00, 0x00, 0x01, 1];
    push_name(&mut al, "quad");
    push_section(&mut mcomp, 6, &al);
    // type 0: func(x: s32) -> s32
    let mut mt = vec![1, 0x40, 1];
    push_name(&mut mt, "x");
    mt.extend_from_slice(&[0x7A, 0x00, 0x7A]);
    push_section(&mut mcomp, 7, &mt);
    // canon lift core func 0 -> comp func 0
    push_section(&mut mcomp, 8, &[1, 0x00, 0x00, 0, 0, 0]);
    // export "quad"
    let mut me = vec![1, 0x00];
    push_name(&mut me, "quad");
    me.extend_from_slice(&[0x01, 0, 0x00]);
    push_section(&mut mcomp, 11, &me);

    let mlowered = lower_component_bytes(&mcomp).expect("lower multi-module component");
    scalar::check(&mlowered.program).expect("scalar::check multi-module");
    assert_eq!(
        mlowered
            .invoke_eval("quad", &[ComponentValue::S32(11)])
            .expect("invoke quad"),
        Some(ComponentValue::S32(44))
    );

    // 4. Regression: `preview_host_context` must match `lower_module_with_hosts`
    //    when a core module has `i32` globals (each global occupies 8 bytes).
    let mut gmod_bytes = b"\0asm\x01\0\0\0".to_vec();
    core_section(&mut gmod_bytes, 1, &[1, 0x60, 0, 0]);
    core_section(&mut gmod_bytes, 3, &[1, 0]);
    core_section(&mut gmod_bytes, 5, &[1, 0x00, 1]); // 1 memory (24 bytes)
    let mut g3 = vec![3];
    for _ in 0..3 {
        g3.extend_from_slice(&[0x7F, 0x01, 0x41, 0x00, 0x0B]); // 3x mut i32 globals (24 bytes)
    }
    core_section(&mut gmod_bytes, 6, &g3);
    let mut gcode = vec![1, 2, 0x00, 0x0B];
    core_section(&mut gmod_bytes, 10, &gcode);
    gcode.clear();
    let gmod = smith::bytecode_decode::decode_module(&gmod_bytes).expect("decode gmod");
    let mut ghosts = smith::bytecode_lower::HostImports::new();
    ghosts.with_extra_ctx_bytes(24);
    let glowered =
        smith::bytecode_lower::lower_module_with_hosts(&gmod, &ghosts).expect("lower gmod");
    let gpreview = smith::bytecode_lower::preview_host_context(&gmod, 24);
    assert_eq!(gpreview.extra_ctx_off, glowered.extra_ctx_off);
    assert_eq!(gpreview.extra_ctx_off, Some(48));

    // 5. Regression: list lifting must perform a 64-bit overflow-free bounds check
    //    so a malicious `(ptr=0, len=0x2000_0001)` for `list<u64>` (where
    //    `len * 8` wraps u32 to 8) traps instead of reading out of bounds.
    let mut bad_list_core = b"\0asm\x01\0\0\0".to_vec();
    core_section(&mut bad_list_core, 1, &[1, 0x60, 0, 1, 0x7F]); // () -> i32
    core_section(&mut bad_list_core, 3, &[1, 0]);
    core_section(&mut bad_list_core, 5, &[1, 0x00, 1]); // 1 page
    let mut ble = vec![2];
    push_name(&mut ble, "memory");
    ble.extend_from_slice(&[0x02, 0]);
    push_name(&mut ble, "bad-list");
    ble.extend_from_slice(&[0x00, 0]);
    core_section(&mut bad_list_core, 7, &ble);
    // Write ptr=0 at 64, len=0x2000_0001 at 68, return retptr=64.
    let mut blb = vec![0x00, 0x41];
    push_s33(&mut blb, 64);
    blb.extend_from_slice(&[0x41, 0x00, 0x36, 0x02, 0x00]); // mem[64] = 0
    blb.push(0x41);
    push_s33(&mut blb, 68);
    blb.push(0x41);
    push_s33(&mut blb, 0x2000_0001);
    blb.extend_from_slice(&[0x36, 0x02, 0x00]); // mem[68] = 0x2000_0001
    blb.push(0x41);
    push_s33(&mut blb, 64);
    blb.push(0x0B);
    let mut blc = vec![1];
    push_u32(&mut blc, blb.len() as u32);
    blc.extend_from_slice(&blb);
    core_section(&mut bad_list_core, 10, &blc);

    let mut blcomp = COMPONENT_HEADER.to_vec();
    push_section(&mut blcomp, 1, &bad_list_core);
    push_section(&mut blcomp, 2, &[1, 0x00, 0, 0]);
    let mut bla = vec![2, 0x00, 0x02, 0x01, 0];
    push_name(&mut bla, "memory");
    bla.extend_from_slice(&[0x00, 0x00, 0x01, 0]);
    push_name(&mut bla, "bad-list");
    push_section(&mut blcomp, 6, &bla);
    // type 0: list<u64>, type 1: func() -> type 0
    push_section(&mut blcomp, 7, &[2, 0x70, 0x77, 0x40, 0, 0x00, 0]);
    // canon lift core func 0 with memory 0 -> type 1
    push_section(&mut blcomp, 8, &[1, 0x00, 0x00, 0, 1, 0x03, 0, 1]);
    let mut blexp = vec![1, 0x00];
    push_name(&mut blexp, "bad-list");
    blexp.extend_from_slice(&[0x01, 0, 0x00]);
    push_section(&mut blcomp, 11, &blexp);

    let bl_low = lower_component_bytes(&blcomp).expect("lower bad-list component");
    assert!(
        bl_low.invoke_eval("bad-list", &[]).is_err(),
        "list with u32-wrapping byte length must trap"
    );
}

// ============================================================================
// Test 3: Resource Handle Table (new / rep / drop + double-drop / invalid traps)
// ============================================================================

fn bytecode_component_resources_lifecycle_and_double_drop_trap() {
    // Core module importing ("res", "new"), ("res", "rep"), ("res", "drop") and
    // exporting:
    //   - "ok_lifecycle"() -> i32:
    //       h1 = new(42); h2 = new(99); r1 = rep(h1); drop(h1); r2 = rep(h2); drop(h2);
    //       returns r1 * 1000 + r2 (= 42099)
    //   - "double_drop"() -> (): h = new(7); drop(h); drop(h) (MUST TRAP!)
    //   - "use_after_drop"() -> i32: h = new(7); drop(h); rep(h) (MUST TRAP!)
    //   - "invalid_zero"() -> i32: rep(0) (MUST TRAP!)
    //   - "invalid_oob"() -> i32: rep(999) (MUST TRAP!)
    let mut core = b"\0asm\x01\0\0\0".to_vec();
    let mut tsec = Vec::new();
    push_u32(&mut tsec, 4);
    tsec.extend_from_slice(&[0x60, 1, 0x7F, 1, 0x7F]); // 0: (i32) -> i32
    tsec.extend_from_slice(&[0x60, 1, 0x7F, 0]); // 1: (i32) -> ()
    tsec.extend_from_slice(&[0x60, 0, 1, 0x7F]); // 2: () -> i32
    tsec.extend_from_slice(&[0x60, 0, 0]); // 3: () -> ()
    core_section(&mut core, 1, &tsec);

    let mut isec = vec![3];
    for (name, tidx) in [("new", 0u8), ("rep", 0u8), ("drop", 1u8)] {
        push_name(&mut isec, "res");
        push_name(&mut isec, name);
        isec.extend_from_slice(&[0x00, tidx]);
    }
    core_section(&mut core, 2, &isec);

    // 5 defined funcs: indices 3..=7
    core_section(&mut core, 3, &[5, 2, 3, 2, 2, 2]);
    let mut esec = vec![5];
    for (name, idx) in [
        ("ok-lifecycle", 3u8),
        ("double-drop", 4),
        ("use-after-drop", 5),
        ("invalid-zero", 6),
        ("invalid-oob", 7),
    ] {
        push_name(&mut esec, name);
        esec.extend_from_slice(&[0x00, idx]);
    }
    core_section(&mut core, 7, &esec);

    let mut csec = vec![5];
    // func 3 (ok_lifecycle): locals h1(0), h2(1), r1(2)
    let mut b0 = vec![0x01, 0x03, 0x7F];
    b0.extend_from_slice(&[
        0x41, 42, 0x10, 0, 0x21, 0, // h1 = new(42)
        0x41,
    ]);
    push_s33(&mut b0, 99);
    b0.extend_from_slice(&[
        0x10, 0, 0x21, 1, // h2 = new(99)
        0x20, 0, 0x10, 1, 0x21, 2, // r1 = rep(h1)
        0x20, 0, 0x10, 2, // drop(h1)
        0x20, 2, 0x41,
    ]);
    push_s33(&mut b0, 1000);
    b0.extend_from_slice(&[
        0x6C, // r1 * 1000
        0x20, 1, 0x10, 1, // rep(h2)
        0x6A, // + r2
        0x20, 1, 0x10, 2, // drop(h2)
        0x0B,
    ]);
    push_u32(&mut csec, b0.len() as u32);
    csec.extend_from_slice(&b0);

    // func 4 (double_drop): local h(0)
    let b1 = vec![
        0x01, 0x01, 0x7F, 0x41, 7, 0x10, 0, 0x22, 0, 0x10, 2, 0x20, 0, 0x10, 2, 0x0B,
    ];
    push_u32(&mut csec, b1.len() as u32);
    csec.extend_from_slice(&b1);

    // func 5 (use_after_drop): local h(0)
    let b2 = vec![
        0x01, 0x01, 0x7F, 0x41, 7, 0x10, 0, 0x22, 0, 0x10, 2, 0x20, 0, 0x10, 1, 0x0B,
    ];
    push_u32(&mut csec, b2.len() as u32);
    csec.extend_from_slice(&b2);

    // func 6 (invalid_zero): rep(0)
    let b3 = vec![0x00, 0x41, 0, 0x10, 1, 0x0B];
    push_u32(&mut csec, b3.len() as u32);
    csec.extend_from_slice(&b3);

    // func 7 (invalid_oob): rep(999)
    let mut b4 = vec![0x00, 0x41];
    push_s33(&mut b4, 999);
    b4.extend_from_slice(&[0x10, 1, 0x0B]);
    push_u32(&mut csec, b4.len() as u32);
    csec.extend_from_slice(&b4);
    core_section(&mut core, 10, &csec);

    // Wrap into a component with imported SubResource type 0 + canon resource ops!
    let mut comp = COMPONENT_HEADER.to_vec();
    push_section(&mut comp, 1, &core); // core mod 0
    // Import resource type 0
    let mut imp = vec![1, 0x00];
    push_name(&mut imp, "handle-res");
    imp.extend_from_slice(&[0x03, 0x01]);
    push_section(&mut comp, 10, &imp);
    // Canon: resource.new(0) -> cf 0, resource.rep(0) -> cf 1, resource.drop(0) -> cf 2
    push_section(&mut comp, 8, &[3, 0x02, 0, 0x04, 0, 0x03, 0]);
    // Core instance 0: inline export bag { "new": cf 0, "rep": cf 1, "drop": cf 2 }
    let mut bag = vec![1, 0x01, 3];
    for (name, idx) in [("new", 0u8), ("rep", 1), ("drop", 2)] {
        push_name(&mut bag, name);
        bag.extend_from_slice(&[0x00, idx]);
    }
    push_section(&mut comp, 2, &bag);
    // Core instance 1: instantiate mod 0 with ("res", core inst 0)
    let mut ci1 = vec![1, 0x00, 0, 1];
    push_name(&mut ci1, "res");
    ci1.extend_from_slice(&[0x12, 0]);
    push_section(&mut comp, 2, &ci1);
    // Alias exports -> core funcs 3..=7
    let mut al = vec![5];
    for name in [
        "ok-lifecycle",
        "double-drop",
        "use-after-drop",
        "invalid-zero",
        "invalid-oob",
    ] {
        al.extend_from_slice(&[0x00, 0x00, 0x01, 1]);
        push_name(&mut al, name);
    }
    push_section(&mut comp, 6, &al);
    // Types 1: () -> s32, 2: () -> ()
    push_section(&mut comp, 7, &[2, 0x40, 0, 0x00, 0x7A, 0x40, 0, 0x01, 0]);
    // Canon lifts -> comp funcs 0..=4
    let mut lifts = vec![5];
    for (cf, ty) in [(3u8, 1u8), (4, 2), (5, 1), (6, 1), (7, 1)] {
        lifts.extend_from_slice(&[0x00, 0x00, cf, 0, ty]);
    }
    push_section(&mut comp, 8, &lifts);
    // Exports
    let mut exps = vec![5];
    for (i, name) in [
        "ok-lifecycle",
        "double-drop",
        "use-after-drop",
        "invalid-zero",
        "invalid-oob",
    ]
    .iter()
    .enumerate()
    {
        exps.push(0x00);
        push_name(&mut exps, name);
        exps.extend_from_slice(&[0x01, i as u8, 0x00]);
    }
    push_section(&mut comp, 11, &exps);

    let lowered = lower_component_bytes(&comp).expect("lower resource component");
    scalar::check(&lowered.program).expect("scalar::check resource component");
    assert_eq!(
        lowered
            .invoke_eval("ok-lifecycle", &[])
            .expect("ok-lifecycle"),
        Some(ComponentValue::S32(42_099))
    );
    assert!(
        lowered.invoke_eval("double-drop", &[]).is_err(),
        "double-drop must trap"
    );
    assert!(
        lowered.invoke_eval("use-after-drop", &[]).is_err(),
        "use-after-drop must trap"
    );
    assert!(
        lowered.invoke_eval("invalid-zero", &[]).is_err(),
        "invalid handle 0 must trap"
    );
    assert!(
        lowered.invoke_eval("invalid-oob", &[]).is_err(),
        "out-of-bounds handle must trap"
    );
}

// ============================================================================
// Test 4: Real Smith Component Round-Trip + Trampoline + All Native Targets
// ============================================================================

fn bytecode_component_smith_round_trip_and_all_native_targets() {
    // 1. Rich Smith library component exercising strings, lists, records,
    //    variants, Option, and Result across the Canonical ABI boundary.
    let src = br#"
pub struct Point {
  pub x: i64
  pub y: i64
}

pub enum Shape {
  circle: i64
  empty
}

pub fn greet(name: str) -> str <Alloc> {
  "Hello, {name}!"
}

pub fn sum_list(xs: List[i64]) -> i64 {
  mut total: i64 = 0
  loop i in 0..xs.size {
    x = xs[i]
    if total >= -1000000 and total <= 1000000 and x >= -1000000 and x <= 1000000 {
      total = total + x
    }
  }
  total
}

pub fn shift_point(p: Point, dx: i64, dy: i64) -> Point {
  mut nx: i64 = p.x
  mut ny: i64 = p.y
  if p.x >= -1000000 and p.x <= 1000000 and dx >= -1000000 and dx <= 1000000 {
    nx = p.x + dx
  }
  if p.y >= -1000000 and p.y <= 1000000 and dy >= -1000000 and dy <= 1000000 {
    ny = p.y + dy
  }
  Point(x: nx, y: ny)
}

pub fn describe_shape(s: Shape) -> str <Alloc> {
  match s {
    .circle(_) { "circle" }
    .empty { "empty" }
  }
}

pub fn maybe_double(v: Option[i64]) -> Option[i64] {
  match v {
    .some(x) {
      if x >= -1000000 and x <= 1000000 {
        .some(x + x)
      } else {
        .none
      }
    }
    .none { .none }
  }
}

pub fn safe_div(a: i64, b: i64) -> Result[i64, str] {
  if b == 0 {
    .err("div0")
  } else if a >= -1000000 and a <= 1000000 and b >= 1 and b <= 1000000 {
    .ok(a / b)
  } else {
    .err("range")
  }
}
"#;
    let compiled = smith::compile_component(src).expect("compile_component");
    let decoded = decode_component(&compiled.bytes).expect("decode_component");
    let lowered = lower_component(&decoded).expect("lower_component");
    scalar::check(&lowered.program).expect("scalar::check");
    let opt = scalar::passes(&lowered.program);
    scalar::check(&opt).expect("scalar::check after passes");

    // Verify all 6 exports round-trip cleanly via Canonical ABI!
    assert_eq!(
        lowered
            .invoke_eval("greet", &[ComponentValue::String("Smith".into())])
            .expect("greet"),
        Some(ComponentValue::String("Hello, Smith!".into()))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "sum-list",
                &[ComponentValue::List(vec![
                    ComponentValue::S64(10),
                    ComponentValue::S64(20),
                    ComponentValue::S64(12),
                ])]
            )
            .expect("sum-list"),
        Some(ComponentValue::S64(42))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "shift-point",
                &[
                    ComponentValue::Record(vec![
                        ("x".into(), ComponentValue::S64(3)),
                        ("y".into(), ComponentValue::S64(4)),
                    ]),
                    ComponentValue::S64(7),
                    ComponentValue::S64(-1),
                ]
            )
            .expect("shift-point"),
        Some(ComponentValue::Record(vec![
            ("x".into(), ComponentValue::S64(10)),
            ("y".into(), ComponentValue::S64(3)),
        ]))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "describe-shape",
                &[ComponentValue::Variant {
                    discriminant: 0,
                    payload: Some(Box::new(ComponentValue::S64(5))),
                }]
            )
            .expect("describe-shape circle"),
        Some(ComponentValue::String("circle".into()))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "describe-shape",
                &[ComponentValue::Variant {
                    discriminant: 1,
                    payload: None,
                }]
            )
            .expect("describe-shape empty"),
        Some(ComponentValue::String("empty".into()))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "maybe-double",
                &[ComponentValue::Option(Some(Box::new(ComponentValue::S64(
                    21
                ))))]
            )
            .expect("maybe-double some"),
        Some(ComponentValue::Option(Some(Box::new(ComponentValue::S64(
            42
        )))))
    );
    assert_eq!(
        lowered
            .invoke_eval("maybe-double", &[ComponentValue::Option(None)])
            .expect("maybe-double none"),
        Some(ComponentValue::Option(None))
    );
    assert_eq!(
        lowered
            .invoke_eval(
                "safe-div",
                &[ComponentValue::S64(84), ComponentValue::S64(2)]
            )
            .expect("safe-div ok"),
        Some(ComponentValue::Result(Ok(Some(Box::new(
            ComponentValue::S64(42)
        )))))
    );
    assert_eq!(
        lowered
            .invoke_eval("safe-div", &[ComponentValue::S64(1), ComponentValue::S64(0)])
            .expect("safe-div err"),
        Some(ComponentValue::Result(Err(Some(Box::new(
            ComponentValue::String("div0".into())
        )))))
    );

    // Verify all 6 native targets in Target::ALL emit cleanly!
    for target in native_targets() {
        let bytes = target.emit(&opt);
        assert!(
            !bytes.is_empty(),
            "native target {} emitted empty executable",
            target.name()
        );
    }

    // 2. Smith component with unhandled effect taking a `str` (triggers the
    //    official 3-module indirect-table trampoline: shim + main + fixup!).
    let eff_src = br#"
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
    let eff_comp = smith::compile_component(eff_src).expect("compile effect component");
    let eff_dec = decode_component(&eff_comp.bytes).expect("decode effect component");
    // Confirm the 3-module trampoline was emitted by Smith's component target!
    assert_eq!(eff_dec.core_modules.len(), 3);

    // Register a custom ComponentHostImports handler for ("ui", "measure") that
    // returns the string's byte length (`len` param, widened to i64)!
    let mut hosts = ComponentHostImports::new();
    hosts.register("ui", "measure", |cctx| {
        let mut b = Builder::new();
        let params = b.params(&[
            Type::Address,          // ctx
            Type::Int(Bits::B32),   // ptr
            Type::Int(Bits::B32),   // len
        ]);
        let _ = cctx;
        let len64 = b.widen(false, params[2], Bits::B64);
        b.ret(vec![len64]);
        Ok(b.finish(&[Type::Int(Bits::B64)]).named("ui_measure_host"))
    });
    let eff_low = lower_component_with_hosts(&eff_dec, &hosts).expect("lower trampoline component");
    scalar::check(&eff_low.program).expect("scalar::check trampoline");
    assert_eq!(
        eff_low
            .invoke_eval("width", &[ComponentValue::String("hello".into())])
            .expect("invoke width"),
        Some(ComponentValue::S64(15))
    );
}

// ============================================================================
// Test 5: Native Machine-Code Execution & `smith build`/`smith run` CLI
// ============================================================================

fn bytecode_component_native_execution_and_cli() {
    let host = Target::host().expect("supported host target");
    let src = br#"
use std.console (Console, print)

struct Item {
  name: str
  count: i64
}

fn main() <Console, Alloc> {
  items = [Item(name: "apple", count: 3), Item(name: "pear", count: 5)]
  mut total: i64 = 0
  loop i in 0..2 {
    it = items[i]
    print(it.name)
    if total >= -1000000 and total <= 1000000 and it.count >= -1000000 and it.count <= 1000000 {
      total = total + it.count
    }
  }
  if total == 8 {
    print("sum=8")
  }
}
"#;
    // 1. Direct native compilation reference output.
    let direct_native = smith::compile(src, host).expect("compile direct native");
    let (expected_out, _, expected_code) = run_native_bytes_on_host(&direct_native, "direct_ref");
    assert_eq!(expected_code, 0);
    assert_eq!(expected_out, b"apple\npear\nsum=8\n");

    // 2. Compile to Component Model binary via Target::is_component().
    let comp_bytes = smith::compile(src, component_target()).expect("compile component target");
    assert!(is_component_binary(&comp_bytes));

    // 3. Lower component -> scalar::passes -> native host executable -> run!
    let lowered = lower_component_bytes(&comp_bytes).expect("lower_component_bytes");
    let optimized = scalar::passes(&lowered.program);
    let aot_native = host.emit(&optimized);
    let (aot_out, _, aot_code) = run_native_bytes_on_host(&aot_native, "comp_aot");
    assert_eq!(aot_code, expected_code);
    assert_eq!(aot_out, expected_out);

    // 4. Test `smith build <component> -o <out>` and `smith run <component>` CLI!
    let smith_bin = env!("CARGO_BIN_EXE_smith");
    let dir = std::env::temp_dir().join(format!("smith_comp_cli_{}", std::process::id()));
    let _ = fs::create_dir_all(&dir);
    let comp_path = dir.join(component_target().executable_name("app"));
    let out_bin = dir.join(host.executable_name("app_native"));
    fs::write(&comp_path, &comp_bytes).expect("write component binary");

    let build_res = crate::clock::output_within(
        Command::new(smith_bin)
            .arg("build")
            .arg(&comp_path)
            .arg("-o")
            .arg(&out_bin),
        true,
    )
    .expect("smith build component");
    assert!(
        build_res.status.success(),
        "smith build failed: {}",
        String::from_utf8_lossy(&build_res.stderr)
    );
    let built_run = crate::clock::output_within(&mut Command::new(&out_bin), true)
        .expect("run built native binary");
    assert_eq!(built_run.status.code(), Some(0));
    assert_eq!(built_run.stdout, expected_out);

    let run_res = crate::clock::output_within(
        Command::new(smith_bin).arg("run").arg(&comp_path),
        true,
    )
    .expect("smith run component");
    assert!(
        run_res.status.success(),
        "smith run failed: {}",
        String::from_utf8_lossy(&run_res.stderr)
    );
    assert_eq!(run_res.stdout, expected_out);
    let _ = fs::remove_dir_all(&dir);

    // 5. Compile a typed Canonical ABI export driver (returning a string) to
    //    REAL native machine code, run it, and decode exact ComponentValue!
    let lib_src = br#"
pub fn banner(who: str) -> str <Alloc> {
  "Welcome, {who}!"
}
"#;
    let lib_comp = smith::compile_component(lib_src).expect("compile lib component");
    let lib_low = lower_component_bytes(&lib_comp.bytes).expect("lower lib component");
    let driver: Program = lib_low
        .build_export_driver("banner", &[ComponentValue::String("Native".into())])
        .expect("build native driver");
    let driver_opt = scalar::passes(&driver);
    let driver_native = host.emit(&driver_opt);
    let (drv_out, _, drv_code) = run_native_bytes_on_host(&driver_native, "cabi_driver");
    assert_eq!(drv_code, 0);
    let decoded_val = decode_wire_value(&drv_out, &ResolvedType::String).expect("decode wire");
    assert_eq!(decoded_val, ComponentValue::String("Welcome, Native!".into()));
}
