//! Tests for the WebAssembly Component Model target (component binary +
//! `.wit` interface description + `cabi_realloc` + Canonical ABI adapters).
//!
//! Discovers the component target dynamically from `Target::ALL` via
//! `Target::is_component`.

use std::process::Command;

use smith::compile_component;
use smith::target::{COMPONENT_HEADER, Target, validate_component};

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::webassembly::node;

pub const ONCE: &[Test] = &[
    (
        "component_binary_header_and_validator_accept_compiled_component_and_reject_corrupt_bytes",
        component_binary_header_and_validator_accept_compiled_component_and_reject_corrupt_bytes,
    ),
    (
        "ui_effect_and_on_event_entrypoint_maps_1_to_1_to_wit_and_runs_in_node",
        ui_effect_and_on_event_entrypoint_maps_1_to_1_to_wit_and_runs_in_node,
    ),
    (
        "cabi_realloc_allocates_aligns_grows_and_copies_in_node",
        cabi_realloc_allocates_aligns_grows_and_copies_in_node,
    ),
    (
        "canonical_abi_roundtrip_primitives_strings_lists_records_variants_options_results_in_node",
        canonical_abi_roundtrip_primitives_strings_lists_records_variants_options_results_in_node,
    ),
    (
        "cli_build_writes_component_binary_and_beside_wit_file",
        cli_build_writes_component_binary_and_beside_wit_file,
    ),
    (
        "aligned_list_returns_after_odd_sized_string_allocation_and_bool_normalization_in_node",
        aligned_list_returns_after_odd_sized_string_allocation_and_bool_normalization_in_node,
    ),
    (
        "component_exporting_pub_fn_status_does_not_collide_with_internal_status",
        component_exporting_pub_fn_status_does_not_collide_with_internal_status,
    ),
    (
        "component_std_telemetry_host_emits_wit_and_runs_in_node",
        component_std_telemetry_host_emits_wit_and_runs_in_node,
    ),
    (
        "range_types_widen_on_export_and_trap_out_of_range_on_import_in_node",
        range_types_widen_on_export_and_trap_out_of_range_on_import_in_node,
    ),
    (
        "linear_handle_and_unhandled_typed_effects_map_to_wit_imports_with_zero_json",
        linear_handle_and_unhandled_typed_effects_map_to_wit_imports_with_zero_json,
    ),
    (
        "cli_emit_wit_and_check_wit_verify_external_host_contract",
        cli_emit_wit_and_check_wit_verify_external_host_contract,
    ),
    (
        "component_std_ui_measure_and_on_event_dispatch_runs_in_node",
        component_std_ui_measure_and_on_event_dispatch_runs_in_node,
    ),
    (
        "component_std_ui_controls_and_morph_run_in_node",
        component_std_ui_controls_and_morph_run_in_node,
    ),
    (
        "component_std_ui_history_focus_dialog_and_oob_run_in_node",
        component_std_ui_history_focus_dialog_and_oob_run_in_node,
    ),
    (
        "component_std_ui_timers_storage_webauthn_and_clipboard_run_in_node",
        component_std_ui_timers_storage_webauthn_and_clipboard_run_in_node,
    ),
    (
        "component_trait_method_with_handled_and_imported_effects",
        component_trait_method_with_handled_and_imported_effects,
    ),
];

fn component_target() -> Target {
    Target::ALL
        .iter()
        .copied()
        .find(|t| t.is_component())
        .expect("a WebAssembly Component target exists in Target::ALL")
}

fn run_node_script(dir: &std::path::Path, script: &str) -> String {
    let script_path = dir.join("run.js");
    std::fs::write(&script_path, script).unwrap();
    let output = crate::clock::output_within(
        Command::new("node").arg(&script_path).current_dir(dir),
        true,
    )
    .unwrap();
    assert!(
        output.status.success(),
        "node script failed:\nstdout: {}\nstderr: {}",
        String::from_utf8_lossy(&output.stdout),
        stderr(&output)
    );
    String::from_utf8(output.stdout).unwrap()
}

fn component_binary_header_and_validator_accept_compiled_component_and_reject_corrupt_bytes() {
    let source = b"fn main() {}\n";
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));

    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    assert!(compiled.core_bytes.starts_with(b"\0asm\x01\0\0\0"));

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.core_modules.len(), 1);
    assert_eq!(validated.exports, vec!["main"]);
    assert_eq!(validated.canon_lifts, 1);
    assert!(compiled.wit.contains("package smith:app;"));
    assert!(compiled.wit.contains("export main: func();"));

    // Corrupt header must be rejected.
    let mut bad_header = compiled.bytes.clone();
    bad_header[4] = 0x01;
    assert!(validate_component(&bad_header).is_err());

    // Truncated component must be rejected.
    assert!(validate_component(&compiled.bytes[..4]).is_err());
    assert!(validate_component(&compiled.bytes[..compiled.bytes.len() - 1]).is_err());

    if node() {
        let dir = folder("component_basic_validate");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const bytes = fs.readFileSync("core.bin");
const mod = new WebAssembly.Module(bytes);
const inst = new WebAssembly.Instance(mod, {});
if (typeof inst.exports.cabi_realloc !== "function") throw new Error("missing cabi_realloc");
if (!(inst.exports.memory instanceof WebAssembly.Memory)) throw new Error("missing memory");
if (typeof inst.exports.main !== "function") throw new Error("missing main");
inst.exports.main();
console.log("ok");
"#,
        );
        assert_eq!(out.trim(), "ok");
    }
}

fn ui_effect_and_on_event_entrypoint_maps_1_to_1_to_wit_and_runs_in_node() {
    let source = br##"
effect Ui {
  fn render(html: str)
  fn swap(target: str, html: str)
  fn set_attr(target: str, name: str, value: str)
}

pub fn on_event(action: str) <Ui> {
  if action == "recenter" {
    set_attr("#arrow", "transform", "rotate(0)")
  }
}
"##;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));

    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    assert!(
        compiled.wit.contains("interface ui {"),
        "WIT missing interface ui:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("set-attr: func(target: string, name: string, value: string);"),
        "WIT missing set-attr:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("import ui;"),
        "WIT missing import ui:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("export on-event: func(action: string);"),
        "WIT missing export on-event:\n{}",
        compiled.wit
    );

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    // Because `ui.set-attr` takes `string` params, the 3-module Component Model
    // indirect-table trampoline is emitted (main + shim + fixup).
    assert_eq!(validated.core_modules.len(), 3);
    assert_eq!(validated.imports, vec!["ui"]);
    assert_eq!(validated.exports, vec!["on-event"]);
    assert_eq!(validated.canon_lowers, 1);
    assert_eq!(validated.canon_lifts, 1);

    if node() {
        let dir = folder("component_ui_effect");
        for (i, core) in validated.core_modules.iter().enumerate() {
            std::fs::write(dir.join(format!("core_{i}.bin")), core).unwrap();
        }
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
// Validate every embedded core module (main, shim, fixup) with V8's WebAssembly validator.
for (let i = 0; i < 3; i++) {
  new WebAssembly.Module(fs.readFileSync(`core_${i}.bin`));
}
const mainMod = new WebAssembly.Module(fs.readFileSync("core_0.bin"));
let memory;
const calls = [];
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
const inst = new WebAssembly.Instance(mainMod, {
  ui: {
    "set-attr"(tPtr, tLen, nPtr, nLen, vPtr, vLen) {
      const target = dec.decode(new Uint8Array(memory.buffer, tPtr, tLen));
      const name = dec.decode(new Uint8Array(memory.buffer, nPtr, nLen));
      const value = dec.decode(new Uint8Array(memory.buffer, vPtr, vLen));
      calls.push([target, name, value]);
    },
  },
});
memory = inst.exports.memory;
function writeStr(s) {
  const bytes = enc.encode(s);
  const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
const [p1, l1] = writeStr("other");
inst.exports["on-event"](p1, l1);
const [p2, l2] = writeStr("recenter");
inst.exports["on-event"](p2, l2);
console.log(JSON.stringify(calls));
"#,
        );
        assert_eq!(
            out.trim(),
            r##"[["#arrow","transform","rotate(0)"]]"##
        );
    }
}

fn cabi_realloc_allocates_aligns_grows_and_copies_in_node() {
    if !node() {
        return;
    }
    let compiled = compile_component(b"fn main() {}\n").unwrap_or_else(|e| panic!("{e:?}"));
    let dir = folder("component_cabi_realloc");
    std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
    let out = run_node_script(
        &dir,
        r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
const inst = new WebAssembly.Instance(mod, {});
const { cabi_realloc, memory } = inst.exports;

// Zero-size returns align.
const z = cabi_realloc(0, 0, 4, 0);
if (z !== 4) throw new Error("zero-size expected 4, got " + z);

// 8-byte aligned allocation.
const p1 = cabi_realloc(0, 0, 8, 32);
if (p1 % 8 !== 0) throw new Error("p1 not 8-byte aligned: " + p1);
const view1 = new Uint8Array(memory.buffer, p1, 32);
for (let i = 0; i < 32; i++) view1[i] = i + 1;

// Realloc with 16-byte alignment copies old bytes.
const p2 = cabi_realloc(p1, 32, 16, 64);
if (p2 % 16 !== 0) throw new Error("p2 not 16-byte aligned: " + p2);
const view2 = new Uint8Array(memory.buffer, p2, 32);
for (let i = 0; i < 32; i++) {
  if (view2[i] !== i + 1) throw new Error("copy mismatch at " + i);
}

// Growth beyond initial page (131072 bytes = 2 pages).
const pagesBefore = memory.buffer.byteLength / 65536;
const p3 = cabi_realloc(0, 0, 16, 131072);
const pagesAfter = memory.buffer.byteLength / 65536;
if (pagesAfter <= pagesBefore) throw new Error("expected memory growth");
new Uint8Array(memory.buffer, p3, 131072).fill(0xAB);
console.log("ok");
"#,
    );
    assert_eq!(out.trim(), "ok");
}

fn canonical_abi_roundtrip_primitives_strings_lists_records_variants_options_results_in_node() {
    let source = br#"
pub struct Point {
  pub x: i32
  pub y: i32
  pub label: str
}

pub enum Action {
  reset
  step: i32
  rename: str
}

pub fn add_nums(a: i32, b: i64, c: f32, d: f64, flag: bool, byte: u8) -> i64 {
  mut sum: i64 = 0
  if flag {
    sum = 1
  }
  if c > 0.0 and d > 0.0 {
    sum = sum + 10
  }
  if a > 0 and b > 0 and byte > 0 {
    sum = sum + 100
  }
  sum
}

pub fn echo_str(s: str) -> str <Alloc> {
  "hi:{s}"
}

pub fn sum_ints(xs: List[i32]) -> i32 {
  mut total: i32 = 0
  loop i in 0..xs.size {
    v = xs[i]
    if total >= -1000000 and total <= 1000000 and v >= -1000000 and v <= 1000000 {
      total = total + v
    }
  }
  total
}

pub fn count_strings(xs: List[str]) -> i32 {
  mut n: i32 = 0
  loop i in 0..xs.size {
    s = xs[i]
    if s.size > 0 and n < 1000000 {
      n = n + 1
    }
  }
  n
}

pub fn shift_point(p: Point, dx: i32) -> Point {
  mut nx: i32 = p.x
  if p.x >= -1000000 and p.x <= 1000000 and dx >= -1000000 and dx <= 1000000 {
    nx = p.x + dx
  }
  Point(x: nx, y: p.y, label: p.label)
}

pub fn describe_action(a: Action) -> i32 {
  match a {
    .reset { 0 }
    .step(n) { n }
    .rename(s) {
      if s == "ok" {
        99
      } else {
        42
      }
    }
  }
}

pub fn unwrap_or(x: Option[i32], fallback: i32) -> i32 {
  match x {
    .some(v) { v }
    .none { fallback }
  }
}

pub fn maybe_double(x: i32) -> Option[i32] {
  if x > 0 and x <= 1000000 {
    .some(x + x)
  } else {
    .none
  }
}

pub fn safe_div(a: i32, b: i32) -> Result[i32, str] {
  if b == 0 {
    .err("zero")
  } else if a >= -1000000 and a <= 1000000 and b >= 1 and b <= 1000000 {
    .ok(a / b)
  } else {
    .err("range")
  }
}
"#;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.exports.len(), 9);
    assert_eq!(validated.canon_lifts, 9);

    // Check WIT contains all compound types.
    for expected in [
        "record point {",
        "variant action {",
        "list<s32>",
        "list<string>",
        "option<s32>",
        "result<s32, string>",
        "export add-nums:",
        "export echo-str:",
        "export sum-ints:",
        "export count-strings:",
        "export shift-point:",
        "export describe-action:",
        "export unwrap-or:",
        "export maybe-double:",
        "export safe-div:",
    ] {
        assert!(
            compiled.wit.contains(expected),
            "WIT missing `{expected}`:\n{}",
            compiled.wit
        );
    }

    if node() {
        let dir = folder("component_cabi_roundtrip");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
const inst = new WebAssembly.Instance(mod, {});
const { cabi_realloc, memory } = inst.exports;
const enc = new TextEncoder();
const dec = new TextDecoder("utf-8");

function allocStr(s) {
  const bytes = enc.encode(s);
  const ptr = cabi_realloc(0, 0, 1, bytes.length);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
function readStr(ptr, len) {
  return dec.decode(new Uint8Array(memory.buffer, ptr, len));
}

// 1. Numeric primitives
const sum = inst.exports["add-nums"](5, 7n, 1.5, 2.5, 1, 3);
if (sum !== 111n) throw new Error("add-nums expected 111n, got " + sum);

// 2. String param + string return via retptr
const [sp, sl] = allocStr("smith");
const retStrPtr = inst.exports["echo-str"](sp, sl);
const dv0 = new DataView(memory.buffer);
const outStr = readStr(dv0.getInt32(retStrPtr, true), dv0.getInt32(retStrPtr + 4, true));
if (outStr !== "hi:smith") throw new Error("echo-str expected hi:smith, got " + outStr);

// 3. Primitive list<s32>
const listPtr = cabi_realloc(0, 0, 4, 12);
const dv1 = new DataView(memory.buffer);
dv1.setInt32(listPtr, 10, true);
dv1.setInt32(listPtr + 4, 20, true);
dv1.setInt32(listPtr + 8, 12, true);
const total = inst.exports["sum-ints"](listPtr, 3);
if (total !== 42) throw new Error("sum-ints expected 42, got " + total);

// 4. Compound list<string>
const [a0, l0] = allocStr("alpha");
const [a1, l1] = allocStr("");
const [a2, l2] = allocStr("beta");
const strListPtr = cabi_realloc(0, 0, 4, 24);
const dv2 = new DataView(memory.buffer);
dv2.setInt32(strListPtr + 0, a0, true);
dv2.setInt32(strListPtr + 4, l0, true);
dv2.setInt32(strListPtr + 8, a1, true);
dv2.setInt32(strListPtr + 12, l1, true);
dv2.setInt32(strListPtr + 16, a2, true);
dv2.setInt32(strListPtr + 20, l2, true);
const nonEmpty = inst.exports["count-strings"](strListPtr, 3);
if (nonEmpty !== 2) throw new Error("count-strings expected 2, got " + nonEmpty);

// 5. Record param + record return via retptr
const [lp, ll] = allocStr("origin");
const retPt = inst.exports["shift-point"](10, 20, lp, ll, 5);
const dv3 = new DataView(memory.buffer);
const px = dv3.getInt32(retPt + 0, true);
const py = dv3.getInt32(retPt + 4, true);
const pl = readStr(dv3.getInt32(retPt + 8, true), dv3.getInt32(retPt + 12, true));
if (px !== 15 || py !== 20 || pl !== "origin") {
  throw new Error(`shift-point mismatch: ${px}, ${py}, ${pl}`);
}

// 6. Variant param (disc=0 reset, disc=1 step(7), disc=2 rename("ok"))
if (inst.exports["describe-action"](0, 0, 0) !== 0) throw new Error("variant reset failed");
if (inst.exports["describe-action"](1, 7, 0) !== 7) throw new Error("variant step failed");
const [okp, okl] = allocStr("ok");
if (inst.exports["describe-action"](2, okp, okl) !== 99) throw new Error("variant rename failed");

// 7. Option<s32> param & return (Canonical ABI: 0=none, 1=some!)
if (inst.exports["unwrap-or"](0, 0, 77) !== 77) throw new Error("option none failed");
if (inst.exports["unwrap-or"](1, 13, 77) !== 13) throw new Error("option some failed");
const optSomePtr = inst.exports["maybe-double"](21);
const dv4 = new DataView(memory.buffer);
if (dv4.getUint8(optSomePtr) !== 1 || dv4.getInt32(optSomePtr + 4, true) !== 42) {
  throw new Error("maybe-double(21) failed");
}
const optNonePtr = inst.exports["maybe-double"](0);
if (dv4.getUint8(optNonePtr) !== 0) {
  throw new Error("maybe-double(0) expected none (0)");
}

// 8. Result<s32, string> return (Canonical ABI: 0=ok, 1=err)
const resOkPtr = inst.exports["safe-div"](84, 2);
const dv5 = new DataView(memory.buffer);
if (dv5.getUint8(resOkPtr) !== 0 || dv5.getInt32(resOkPtr + 4, true) !== 42) {
  throw new Error("safe-div(84, 2) failed");
}
const resErrPtr = inst.exports["safe-div"](10, 0);
if (dv5.getUint8(resErrPtr) !== 1) throw new Error("safe-div(10, 0) expected err (1)");
const errMsg = readStr(dv5.getInt32(resErrPtr + 4, true), dv5.getInt32(resErrPtr + 8, true));
if (errMsg !== "zero") throw new Error("safe-div err message expected zero, got " + errMsg);

console.log("all-passed");
"#,
        );
        assert_eq!(out.trim(), "all-passed");
    }
}

fn cli_build_writes_component_binary_and_beside_wit_file() {
    let target = component_target();
    let dir = folder("component_cli_build");
    std::fs::write(
        dir.join("app.smith"),
        r#"
effect Greeter {
  fn greet(who: str)
}

pub fn run(name: str) <Greeter> {
  greet(name)
}
"#,
    )
    .unwrap();
    let built = smith(&dir, &["build", "--target", target.name(), "app.smith"]);
    assert!(built.status.success(), "{}", stderr(&built));

    let out_bytes = std::fs::read(dir.join(target.executable_name("app"))).expect("component written");
    let wit_text = std::fs::read_to_string(dir.join("app.wit")).expect("app.wit written");
    assert!(out_bytes.starts_with(&COMPONENT_HEADER));
    let validated = validate_component(&out_bytes).expect("CLI output is valid component");
    assert_eq!(validated.imports, vec!["greeter"]);
    assert_eq!(validated.exports, vec!["run"]);
    assert!(wit_text.contains("interface greeter {"));
    assert!(wit_text.contains("export run: func(name: string);"));
}

fn aligned_list_returns_after_odd_sized_string_allocation_and_bool_normalization_in_node() {
    let source = br#"
pub fn make_strings() -> List[str] <Alloc> {
  ["one", "two"]
}

pub fn make_i64s() -> List[i64] <Alloc> {
  [100, 200]
}

pub fn bool_to_i32(flag: bool) -> i32 {
  if flag {
    1
  } else {
    0
  }
}
"#;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.exports.len(), 3);

    if node() {
        let dir = folder("component_align_and_bool");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
const inst = new WebAssembly.Instance(mod, {});
const { cabi_realloc, memory } = inst.exports;
const dec = new TextDecoder("utf-8");

// Allocate a 3-byte string with align=1 first to stress HEAP alignment.
const odd = cabi_realloc(0, 0, 1, 3);
new Uint8Array(memory.buffer, odd, 3).set([97, 98, 99]);

// Returning List[str] must have 4-byte aligned pointer.
const strRet = inst.exports["make-strings"]();
const dv0 = new DataView(memory.buffer);
const strPtr = dv0.getUint32(strRet, true);
const strLen = dv0.getUint32(strRet + 4, true);
if (strPtr % 4 !== 0) throw new Error("list<string> ptr not 4-byte aligned: " + strPtr);
if (strLen !== 2) throw new Error("list<string> len expected 2, got " + strLen);
const s0 = dec.decode(new Uint8Array(memory.buffer, dv0.getUint32(strPtr, true), dv0.getUint32(strPtr + 4, true)));
const s1 = dec.decode(new Uint8Array(memory.buffer, dv0.getUint32(strPtr + 8, true), dv0.getUint32(strPtr + 12, true)));
if (s0 !== "one" || s1 !== "two") throw new Error(`list<string> mismatch: ${s0}, ${s1}`);

// Allocate another 3-byte string before returning List[i64].
cabi_realloc(0, 0, 1, 3);
const i64Ret = inst.exports["make-i64s"]();
const dv1 = new DataView(memory.buffer);
const i64Ptr = dv1.getUint32(i64Ret, true);
const i64Len = dv1.getUint32(i64Ret + 4, true);
if (i64Ptr % 8 !== 0) throw new Error("list<s64> ptr not 8-byte aligned: " + i64Ptr);
if (i64Len !== 2) throw new Error("list<s64> len expected 2, got " + i64Len);
const v0 = dv1.getBigInt64(i64Ptr, true);
const v1 = dv1.getBigInt64(i64Ptr + 8, true);
if (v0 !== 100n || v1 !== 200n) throw new Error(`list<s64> mismatch: ${v0}, ${v1}`);

// Canonical ABI bool normalization: any non-zero value is true.
if (inst.exports["bool-to-i32"](0) !== 0) throw new Error("bool(0) failed");
if (inst.exports["bool-to-i32"](1) !== 1) throw new Error("bool(1) failed");
if (inst.exports["bool-to-i32"](2) !== 1) throw new Error("bool(2) failed");
if (inst.exports["bool-to-i32"](42) !== 1) throw new Error("bool(42) failed");

console.log("ok");
"#,
        );
        assert_eq!(out.trim(), "ok");
    }
}

fn component_exporting_pub_fn_status_does_not_collide_with_internal_status() {
    let source = b"pub fn status() -> i32 { 200 }\n";
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.exports, vec!["status"]);
    assert!(compiled.wit.contains("export status: func() -> s32;"));

    if node() {
        let dir = folder("component_pub_status");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
// V8 rejects any core module with duplicate export names.
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
const inst = new WebAssembly.Instance(mod, {});
const code = inst.exports.status();
if (code !== 200) throw new Error("expected status() === 200, got " + code);
console.log("ok");
"#,
        );
        assert_eq!(out.trim(), "ok");
    }
}

fn component_std_telemetry_host_emits_wit_and_runs_in_node() {
    let source = br#"
use std.telemetry (Log, Trace)
use std.telemetry

fn work(id: str) -> i32 <Log, Trace, Alloc> {
  telemetry.span("work", [telemetry.attr("item.id", id)]) {
    telemetry.info("running", [telemetry.attr("item.id", id)])
    7
  }
}

pub fn run(id: str) -> i32 <Alloc> {
  telemetry.host { work(id) }
}
"#;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));

    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    assert!(
        compiled.wit.contains("interface telemetry {"),
        "WIT missing interface telemetry:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("emit: func(ptr: u32, len: u32);"),
        "WIT missing telemetry.emit:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("span-enter: func(ptr: u32, len: u32) -> s32;"),
        "WIT missing telemetry.span-enter:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("span-exit: func(span-id: u32);"),
        "WIT missing telemetry.span-exit:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("import telemetry;"),
        "WIT missing import telemetry:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("export run: func(id: string) -> s32;"),
        "WIT missing export run:\n{}",
        compiled.wit
    );

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.imports, vec!["telemetry"]);
    assert_eq!(validated.exports, vec!["run"]);
    assert_eq!(validated.canon_lowers, 3);
    assert_eq!(validated.canon_lifts, 1);

    if node() {
        let dir = folder("component_std_telemetry");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
let memory;
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
let nextSpan = 10;
const events = [];
const inst = new WebAssembly.Instance(mod, {
  telemetry: {
    emit(ptr, len) {
      const payload = JSON.parse(dec.decode(new Uint8Array(memory.buffer, ptr, len)));
      events.push({ kind: "emit", message: payload.message, item: payload.attributes["item.id"] });
    },
    span_enter(ptr, len) {
      const payload = JSON.parse(dec.decode(new Uint8Array(memory.buffer, ptr, len)));
      const id = nextSpan++;
      events.push({ kind: "enter", id, name: payload.name, item: payload.attributes["item.id"] });
      return id;
    },
    span_exit(id) {
      events.push({ kind: "exit", id });
    },
  },
});
memory = inst.exports.memory;
const bytes = enc.encode("42");
const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
const got = inst.exports.run(ptr, bytes.length);
if (got !== 7) throw new Error("expected 7, got " + got);
console.log(JSON.stringify(events));
"#,
        );
        assert_eq!(
            out.trim(),
            r#"[{"kind":"enter","id":10,"name":"work","item":"42"},{"kind":"emit","message":"running","item":"42"},{"kind":"exit","id":10}]"#
        );
    }
}

fn range_types_widen_on_export_and_trap_out_of_range_on_import_in_node() {
    let source = br#"
pub fn next_hour(hour: 0..24) -> 0..24 {
  if hour < 23 {
    hour + 1
  } else {
    0
  }
}

pub fn shift_delta(delta: -10..10) -> -10..10 {
  if delta < 9 {
    delta + 1
  } else {
    -10
  }
}

pub fn check_port(port: 1..1000) -> 1..1000 {
  port
}

pub fn sum_hours(hours: List[0..24]) -> i32 {
  mut total: i32 = 0
  loop i in 0..hours.size {
    h = hours[i]
    if total <= 1000000 {
      total = total + h
    }
  }
  total
}
"#;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(
        validated.exports,
        vec!["next-hour", "shift-delta", "check-port", "sum-hours"]
    );
    assert!(
        compiled.wit.contains("export next-hour: func(hour: u8) -> u8;"),
        "WIT missing widened u8 range:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("export shift-delta: func(delta: s8) -> s8;"),
        "WIT missing widened s8 range:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("export check-port: func(port: u16) -> u16;"),
        "WIT missing widened u16 range:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("export sum-hours: func(hours: list<u8>) -> s32;"),
        "WIT missing widened list<u8> range:\n{}",
        compiled.wit
    );

    if node() {
        let dir = folder("component_range_types");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
const inst = new WebAssembly.Instance(mod, {});
const { cabi_realloc, memory } = inst.exports;

function assertTraps(fn, label) {
  let trapped = false;
  try {
    fn();
  } catch (e) {
    if (e instanceof WebAssembly.RuntimeError) trapped = true;
    else throw e;
  }
  if (!trapped) throw new Error("expected trap for " + label);
}

// Valid u8 range 0..24
if (inst.exports["next-hour"](0) !== 1) throw new Error("next-hour(0) failed");
if (inst.exports["next-hour"](23) !== 0) throw new Error("next-hour(23) failed");
assertTraps(() => inst.exports["next-hour"](24), "next-hour(24)");
assertTraps(() => inst.exports["next-hour"](255), "next-hour(255)");

// Valid s8 range -10..10 (inclusive -10..=9)
const d0 = (inst.exports["shift-delta"](-10) << 24) >> 24;
if (d0 !== -9) throw new Error("shift-delta(-10) expected -9, got " + d0);
const d1 = (inst.exports["shift-delta"](9) << 24) >> 24;
if (d1 !== -10) throw new Error("shift-delta(9) expected -10, got " + d1);
assertTraps(() => inst.exports["shift-delta"](-11), "shift-delta(-11)");
assertTraps(() => inst.exports["shift-delta"](10), "shift-delta(10)");

// Valid u16 range 1..1000 (inclusive 1..=999)
if (inst.exports["check-port"](1) !== 1) throw new Error("check-port(1) failed");
if (inst.exports["check-port"](999) !== 999) throw new Error("check-port(999) failed");
assertTraps(() => inst.exports["check-port"](0), "check-port(0)");
assertTraps(() => inst.exports["check-port"](1000), "check-port(1000)");

// List[0..24] validates every element
const pGood = cabi_realloc(0, 0, 1, 3);
new Uint8Array(memory.buffer, pGood, 3).set([1, 10, 23]);
if (inst.exports["sum-hours"](pGood, 3) !== 34) throw new Error("sum-hours valid failed");

const pBad = cabi_realloc(0, 0, 1, 3);
new Uint8Array(memory.buffer, pBad, 3).set([1, 24, 5]);
assertTraps(() => inst.exports["sum-hours"](pBad, 3), "sum-hours out-of-range element");

console.log("ok");
"#,
        );
        assert_eq!(out.trim(), "ok");
    }
}

fn linear_handle_and_unhandled_typed_effects_map_to_wit_imports_with_zero_json() {
    let source = br#"
pub struct Tx {
  id: Nat
}

without Copy for Tx
without Discard for Tx

pub struct SqlRow {
  pub row_id: i32
  pub label_text: str
}

effect Sql {
  fn begin() -> Result[Tx, str]
  fn execute(tx: Tx, query_text: str) -> Result[u64, str]
  fn commit(tx: take Tx) -> Result[(), str]
  fn rollback(tx: take Tx) -> Result[(), str]
}

effect Sse {
  fn push_event(event_name: str, body_text: str)
}

pub fn handle_web(ledger_id: i32, path: str) -> Result[i32, str] <Sql, Sse, Alloc> {
  match begin() {
    .err(msg) { .err(msg) }
    .ok(tx) {
      match execute(tx, path) {
        .err(msg) {
          _ = rollback(take tx)
          .err(msg)
        }
        .ok(affected) {
          _ = commit(take tx)
          push_event("updated", path)
          if affected > 0 and ledger_id >= 0 and ledger_id <= 1000000 {
            .ok(ledger_id + 1)
          } else {
            .ok(ledger_id)
          }
        }
      }
    }
  }
}
"#;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&compiled.bytes).expect("valid component binary");

    // Library/plugin component: no `main`, only `pub fn` exported in kebab-case.
    assert_eq!(validated.exports, vec!["handle-web"]);
    assert_eq!(validated.imports, vec!["sql", "sse"]);

    for expected in [
        "interface sql {",
        "begin: func() -> result<u64, string>;",
        "execute: func(tx: u64, query-text: string) -> result<u64, string>;",
        "commit: func(tx: u64) -> result<_, string>;",
        "rollback: func(tx: u64) -> result<_, string>;",
        "interface sse {",
        "push-event: func(event-name: string, body-text: string);",
        "import sql;",
        "import sse;",
        "export handle-web: func(ledger-id: s32, path: string) -> result<s32, string>;",
    ] {
        assert!(
            compiled.wit.contains(expected),
            "WIT missing `{expected}`:\n{}",
            compiled.wit
        );
    }
    assert!(
        !compiled.wit.contains("export main:"),
        "library component should not export main:\n{}",
        compiled.wit
    );

    if node() {
        let dir = folder("component_typed_sql_sse");
        std::fs::write(dir.join("core.bin"), &compiled.core_bytes).unwrap();
        let out = run_node_script(
            &dir,
            r#"
const fs = require("fs");
const mod = new WebAssembly.Module(fs.readFileSync("core.bin"));
let memory;
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
const log = [];

const inst = new WebAssembly.Instance(mod, {
  sql: {
    begin(retptr) {
      log.push("begin");
      const dv = new DataView(memory.buffer);
      dv.setUint8(retptr, 0); // ok
      dv.setBigUint64(retptr + 8, 77n, true);
    },
    execute(tx, qPtr, qLen, retptr) {
      const q = dec.decode(new Uint8Array(memory.buffer, qPtr, qLen));
      log.push(`exec:${tx}:${q}`);
      const dv = new DataView(memory.buffer);
      dv.setUint8(retptr, 0); // ok
      dv.setBigUint64(retptr + 8, 1n, true);
    },
    commit(tx, retptr) {
      log.push(`commit:${tx}`);
      const dv = new DataView(memory.buffer);
      dv.setUint8(retptr, 0); // ok
    },
    rollback(tx, retptr) {
      log.push(`rollback:${tx}`);
      const dv = new DataView(memory.buffer);
      dv.setUint8(retptr, 0); // ok
    },
  },
  sse: {
    "push-event"(ePtr, eLen, bPtr, bLen) {
      const ev = dec.decode(new Uint8Array(memory.buffer, ePtr, eLen));
      const body = dec.decode(new Uint8Array(memory.buffer, bPtr, bLen));
      log.push(`sse:${ev}:${body}`);
    },
  },
});
memory = inst.exports.memory;
const bytes = enc.encode("/items");
const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
const ret = inst.exports["handle-web"](41, ptr, bytes.length);
const dv = new DataView(memory.buffer);
if (dv.getUint8(ret) !== 0 || dv.getInt32(ret + 4, true) !== 42) {
  throw new Error("handle-web expected ok(42)");
}
console.log(log.join("|"));
"#,
        );
        assert_eq!(out.trim(), "begin|exec:77:/items|commit:77|sse:updated:/items");
    }
}

fn cli_emit_wit_and_check_wit_verify_external_host_contract() {
    let target = component_target();
    let dir = folder("component_cli_wit_flags");
    std::fs::write(
        dir.join("plugin.smith"),
        r#"
pub struct Item {
  pub item_id: i32
  pub title: str
}

effect Store {
  fn save_item(item: Item) -> Result[u64, str]
}

pub fn handle_web(ledger_id: i32, title: str) -> Result[u64, str] <Store> {
  save_item(Item(item_id: ledger_id, title: title))
}
"#,
    )
    .unwrap();

    // 1. Matching external host WIT contract (with comments & versioned package).
    let matching_wit = dir.join("host.wit");
    std::fs::write(
        &matching_wit,
        r#"
// External host plugin contract
package smith:plugin@0.1.0;

interface store {
  record item {
    item-id: s32,
    title: string,
  }
  save-item: func(item: item) -> result<u64, string>;
}

world plugin {
  import store;
  export handle-web: func(ledger-id: s32, title: string) -> result<u64, string>;
}
"#,
    )
    .unwrap();

    let ok_build = smith(
        &dir,
        &[
            "build",
            "--target",
            target.name(),
            "--emit-wit",
            "--check-wit",
            "host.wit",
            "plugin.smith",
        ],
    );
    assert!(ok_build.status.success(), "{}", stderr(&ok_build));
    let emitted_wit = std::fs::read_to_string(dir.join("plugin.wit")).expect("plugin.wit written");
    assert!(emitted_wit.contains("export handle-web:"));

    // 2. Missing export in component -> must fail with clear diagnostic.
    std::fs::write(
        dir.join("missing_export.wit"),
        r#"
package smith:plugin;
interface store {
  record item { item-id: s32, title: string }
  save-item: func(item: item) -> result<u64, string>;
}
world plugin {
  import store;
  export handle-web: func(ledger-id: s32, title: string) -> result<u64, string>;
  export handle-mcp: func(tool: string) -> string;
}
"#,
    )
    .unwrap();
    let bad_missing_export = smith(
        &dir,
        &[
            "build",
            "--target",
            target.name(),
            "--check-wit",
            "missing_export.wit",
            "plugin.smith",
        ],
    );
    assert!(!bad_missing_export.status.success());
    let msg = stderr(&bad_missing_export);
    assert!(
        msg.contains("missing export") && msg.contains("handle-mcp"),
        "expected missing export diagnostic, got: {msg}"
    );

    // 3. Export signature mismatch -> must fail with clear diagnostic.
    std::fs::write(
        dir.join("wrong_export_sig.wit"),
        r#"
package smith:plugin;
interface store {
  record item { item-id: s32, title: string }
  save-item: func(item: item) -> result<u64, string>;
}
world plugin {
  import store;
  export handle-web: func(ledger-id: s64, title: string) -> string;
}
"#,
    )
    .unwrap();
    let bad_export_sig = smith(
        &dir,
        &[
            "build",
            "--target",
            target.name(),
            "--check-wit",
            "wrong_export_sig.wit",
            "plugin.smith",
        ],
    );
    assert!(!bad_export_sig.status.success());
    let msg = stderr(&bad_export_sig);
    assert!(
        msg.contains("handle-web") && msg.contains("signature"),
        "expected export signature mismatch diagnostic, got: {msg}"
    );

    // 4. Missing import interface in host contract -> must fail with clear diagnostic.
    std::fs::write(
        dir.join("missing_import.wit"),
        r#"
package smith:plugin;
world plugin {
  export handle-web: func(ledger-id: s32, title: string) -> result<u64, string>;
}
"#,
    )
    .unwrap();
    let bad_missing_import = smith(
        &dir,
        &[
            "build",
            "--target",
            target.name(),
            "--check-wit",
            "missing_import.wit",
            "plugin.smith",
        ],
    );
    assert!(!bad_missing_import.status.success());
    let msg = stderr(&bad_missing_import);
    assert!(
        msg.contains("store") && msg.contains("not provided"),
        "expected missing import diagnostic, got: {msg}"
    );

    // 5. Import function signature mismatch -> must fail with clear diagnostic.
    std::fs::write(
        dir.join("wrong_import_sig.wit"),
        r#"
package smith:plugin;
interface store {
  record item { item-id: s32, title: string }
  save-item: func(item: item) -> s32;
}
world plugin {
  import store;
  export handle-web: func(ledger-id: s32, title: string) -> result<u64, string>;
}
"#,
    )
    .unwrap();
    let bad_import_sig = smith(
        &dir,
        &[
            "build",
            "--target",
            target.name(),
            "--check-wit",
            "wrong_import_sig.wit",
            "plugin.smith",
        ],
    );
    assert!(!bad_import_sig.status.success());
    let msg = stderr(&bad_import_sig);
    assert!(
        msg.contains("store.save-item") && msg.contains("signature"),
        "expected import signature mismatch diagnostic, got: {msg}"
    );
}

fn component_std_ui_measure_and_on_event_dispatch_runs_in_node() {
    let source = br##"use std.ui (Ui, dispatch_event, measure, set_attr, swap)

struct DragArg {
  target: str
  dx: Int
}

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "drag" {
      _ = dispatch_event(payload) { arg: DragArg ->
        r = measure(arg.target)
        set_attr(arg.target, "data-rect", "{r.x},{r.y},{r.width},{r.height}:{arg.dx}")
        swap(arg.target, .inner, "<span>moved</span>")
      }
    }
    _ { }
  }
}
"##;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    assert!(
        compiled.wit.contains("interface ui {"),
        "WIT missing interface ui:\n{}",
        compiled.wit
    );
    assert!(
        compiled.wit.contains("record rect {"),
        "WIT missing record rect:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("measure: func(target: string) -> rect;"),
        "WIT missing measure:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("export on-event: func(id: string, payload: string);"),
        "WIT missing export on-event:\n{}",
        compiled.wit
    );

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.imports, vec!["ui"]);
    assert_eq!(validated.exports, vec!["on-event"]);

    if node() {
        let dir = folder("component_std_ui_phase2");
        for (i, core) in validated.core_modules.iter().enumerate() {
            std::fs::write(dir.join(format!("core_{i}.bin")), core).unwrap();
        }
        let out = run_node_script(
            &dir,
            r##"
const fs = require("fs");
for (let i = 0; i < 3; i++) {
  new WebAssembly.Module(fs.readFileSync(`core_${i}.bin`));
}
const mainMod = new WebAssembly.Module(fs.readFileSync("core_0.bin"));
let memory;
const calls = [];
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
const inst = new WebAssembly.Instance(mainMod, {
  ui: {
    measure(tPtr, tLen, retPtr) {
      const target = dec.decode(new Uint8Array(memory.buffer, tPtr, tLen));
      calls.push(["measure", target]);
      const dv = new DataView(memory.buffer);
      dv.setFloat32(retPtr + 0, 10.5, true);
      dv.setFloat32(retPtr + 4, 20.0, true);
      dv.setFloat32(retPtr + 8, 320.0, true);
      dv.setFloat32(retPtr + 12, 180.0, true);
    },
    "set-attr"(tPtr, tLen, nPtr, nLen, vPtr, vLen) {
      const target = dec.decode(new Uint8Array(memory.buffer, tPtr, tLen));
      const name = dec.decode(new Uint8Array(memory.buffer, nPtr, nLen));
      const value = dec.decode(new Uint8Array(memory.buffer, vPtr, vLen));
      calls.push(["set-attr", target, name, value]);
    },
    swap(tPtr, tLen, mode, hPtr, hLen) {
      const target = dec.decode(new Uint8Array(memory.buffer, tPtr, tLen));
      const html = dec.decode(new Uint8Array(memory.buffer, hPtr, hLen));
      calls.push(["swap", target, mode, html]);
    },
  },
});
memory = inst.exports.memory;
function writeStr(s) {
  const bytes = enc.encode(s);
  const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
  new Uint8Array(memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
const [idPtr, idLen] = writeStr("drag");
const [pPtr, pLen] = writeStr('{"target":"#card","dx":5}');
inst.exports["on-event"](idPtr, idLen, pPtr, pLen);
console.log(JSON.stringify(calls));
"##,
        );
        assert_eq!(
            out.trim(),
            r##"[["measure","#card"],["set-attr","#card","data-rect","10.5,20.0,320.0,180.0:5"],["swap","#card",0,"<span>moved</span>"]]"##
        );
    }
}

fn component_trait_method_with_handled_and_imported_effects() {
    let handled_source = br#"
use std.sql

struct Item {
  id: Int
  name: str
}

pub fn run_handled() -> str <Alloc> {
  sql.SqlRo(
    query: fn(stmt) {
      match stmt {
        .fragment(frag) {
          rendered = sql.render_fragment_sqlite(frag)
          row = sql.RowData(columns: [
            sql.ColumnValue(name: "id", value: .integer(7)),
            sql.ColumnValue(name: "name", value: .text(rendered.sql)),
          ])
          .ok([row])
        }
        _ { .ok([]) }
      }
    },
    body: {
      f = sql.fragment("SELECT id, name FROM items")
      res: Result[List[Item], sql.Error] = sql.query_fragment(f)
      match res {
        .ok(items) {
          if items.size == 1 {
            items[0].name
          } else {
            "empty"
          }
        }
        .err(_) { "err" }
      }
    },
  )
}
"#;
    let handled = compile_component(handled_source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&handled.bytes).expect("valid handled component");
    assert_eq!(validated.exports, vec!["run-handled"]);
    assert!(
        !handled.wit.contains("import sql"),
        "handled SqlRo should not become a WIT import:\n{}",
        handled.wit
    );

    let imported_source = br#"
effect Store {
  fn read_key(k: str) -> str <Alloc>
}

trait Loader[T] {
  fn load(k: str) -> T <Store, Alloc>
}

impl Loader[str] {
  fn load(k: str) -> str <Store, Alloc> {
    read_key(k)
  }
}

pub fn get_value(k: str) -> str <Store, Alloc> {
  load(k)
}
"#;
    let imported = compile_component(imported_source).unwrap_or_else(|e| panic!("{e:?}"));
    let validated = validate_component(&imported.bytes).expect("valid imported component");
    assert_eq!(validated.exports, vec!["get-value"]);
    assert!(
        imported.wit.contains("read-key"),
        "unhandled Store effect should be lowered to a WIT import:\n{}",
        imported.wit
    );
}

fn component_std_ui_controls_and_morph_run_in_node() {
    let source = br##"use std.ui (KeyEvent, SubmitEvent, Ui, dispatch_event, form_field, get_checked, get_value, set_checked, set_value, swap)

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "save" {
      _ = dispatch_event(payload) { ev: SubmitEvent ->
        cur = get_value("#title")
        done = get_checked("#done")
        label = match form_field(ev, "title") {
          .some(v) { v }
          .none { cur }
        }
        set_value("#title", "")
        set_checked("#done", not done)
        swap("#list", .morph, "<li id=\"n\">{label}:{done}</li>")
      }
    }
    "shortcut" {
      _ = dispatch_event(payload) { ev: KeyEvent ->
        if (ev.meta or ev.ctrl) and ev.key == "k" {
          swap("#palette", .outer_morph, "<dialog id=\"palette\" open>Search</dialog>")
        }
      }
    }
    _ { }
  }
}
"##;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    assert!(
        compiled.wit.contains("morph") && compiled.wit.contains("outer-morph"),
        "WIT missing morph/outer-morph:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("get-value: func(target: string) -> string;"),
        "WIT missing get-value:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("set-value: func(target: string, value: string);"),
        "WIT missing set-value:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("get-checked: func(target: string) -> bool;"),
        "WIT missing get-checked:\n{}",
        compiled.wit
    );
    assert!(
        compiled
            .wit
            .contains("set-checked: func(target: string, checked: bool);"),
        "WIT missing set-checked:\n{}",
        compiled.wit
    );

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.imports, vec!["ui"]);
    assert_eq!(validated.exports, vec!["on-event"]);

    if node() {
        let dir = folder("component_std_ui_controls_morph");
        for (i, core) in validated.core_modules.iter().enumerate() {
            std::fs::write(dir.join(format!("core_{i}.bin")), core).unwrap();
        }
        let out = run_node_script(
            &dir,
            r##"
const fs = require("fs");
const mainMod = new WebAssembly.Module(fs.readFileSync("core_0.bin"));
let inst;
const calls = [];
const values = { "#title": "Draft" };
const checked = { "#done": true };
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
function readStr(p, l) {
  return dec.decode(new Uint8Array(inst.exports.memory.buffer, p, l));
}
function writeStr(s) {
  const bytes = enc.encode(s);
  const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
  if (bytes.length > 0) new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
inst = new WebAssembly.Instance(mainMod, {
  ui: {
    "get-value"(tPtr, tLen, retPtr) {
      const target = readStr(tPtr, tLen);
      const val = values[target] || "";
      calls.push(["get-value", target, val]);
      const [p, l] = writeStr(val);
      const dv = new DataView(inst.exports.memory.buffer);
      dv.setUint32(retPtr + 0, p, true);
      dv.setUint32(retPtr + 4, l, true);
    },
    "set-value"(tPtr, tLen, vPtr, vLen) {
      const target = readStr(tPtr, tLen);
      const val = readStr(vPtr, vLen);
      values[target] = val;
      calls.push(["set-value", target, val]);
    },
    "get-checked"(tPtr, tLen) {
      const target = readStr(tPtr, tLen);
      const flag = Boolean(checked[target]);
      calls.push(["get-checked", target, flag]);
      return flag ? 1 : 0;
    },
    "set-checked"(tPtr, tLen, flag) {
      const target = readStr(tPtr, tLen);
      checked[target] = Boolean(flag);
      calls.push(["set-checked", target, Boolean(flag)]);
    },
    swap(tPtr, tLen, mode, hPtr, hLen) {
      calls.push(["swap", readStr(tPtr, tLen), mode, readStr(hPtr, hLen)]);
    },
  },
});
function callEvent(id, payload) {
  const [iP, iL] = writeStr(id);
  const [pP, pL] = writeStr(payload);
  inst.exports["on-event"](iP, iL, pP, pL);
}
callEvent("save", JSON.stringify({ fields: [{ name: "title", value: "Eggs" }], query: "title=Eggs" }));
callEvent("shortcut", JSON.stringify({ key: "k", meta: true, ctrl: false, shift: false, alt: false, repeat: false }));
console.log(JSON.stringify(calls));
"##,
        );
        assert_eq!(
            out.trim(),
            concat!(
                r##"[["get-value","#title","Draft"],"##,
                r##"["get-checked","#done",true],"##,
                r##"["set-value","#title",""],"##,
                r##"["set-checked","#done",false],"##,
                r##"["swap","#list",5,"<li id=\"n\">Eggs:true</li>"],"##,
                r##"["swap","#palette",6,"<dialog id=\"palette\" open>Search</dialog>"]]"##,
            )
        );
    }
}

fn component_std_ui_history_focus_dialog_and_oob_run_in_node() {
    let source = br##"use std.ui (PopstateEvent, ToggleEvent, Ui, blur, close_dialog, dispatch_event, focus, hide_popover, location, push_url, replace_url, scroll_into_view, show_modal, show_popover, swap, toggle_popover)

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "route" {
      _ = dispatch_event(payload) { ev: PopstateEvent ->
        prev = location()
        push_url(ev.url)
        replace_url("{ev.url}&seen=1")
        swap("#main", .inner, "<p>{prev}->{ev.url}</p><span id=\"badge\" data-smith-oob=\"inner:#badge\">7</span>")
        scroll_into_view("#main")
      }
    }
    "overlay" {
      _ = dispatch_event(payload) { ev: ToggleEvent ->
        if ev.open {
          show_modal("#dlg")
          focus("#dlg-input")
          show_popover("#tip")
        } else {
          blur("#dlg-input")
          close_dialog("#dlg")
          hide_popover("#tip")
          toggle_popover("#tip")
        }
      }
    }
    _ { }
  }
}
"##;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    for expected in [
        "push-url: func(url: string);",
        "replace-url: func(url: string);",
        "location: func() -> string;",
        "focus: func(target: string);",
        "blur: func(target: string);",
        "scroll-into-view: func(target: string);",
        "show-modal: func(target: string);",
        "close-dialog: func(target: string);",
        "show-popover: func(target: string);",
        "hide-popover: func(target: string);",
        "toggle-popover: func(target: string);",
    ] {
        assert!(
            compiled.wit.contains(expected),
            "WIT missing `{expected}`:\n{}",
            compiled.wit
        );
    }

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.imports, vec!["ui"]);
    assert_eq!(validated.exports, vec!["on-event"]);

    if node() {
        let dir = folder("component_std_ui_shell_controls");
        for (i, core) in validated.core_modules.iter().enumerate() {
            std::fs::write(dir.join(format!("core_{i}.bin")), core).unwrap();
        }
        let out = run_node_script(
            &dir,
            r##"
const fs = require("fs");
const mainMod = new WebAssembly.Module(fs.readFileSync("core_0.bin"));
let inst;
const calls = [];
let curLoc = "/start";
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
function readStr(p, l) {
  return dec.decode(new Uint8Array(inst.exports.memory.buffer, p, l));
}
function writeStr(s) {
  const bytes = enc.encode(s);
  const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
  if (bytes.length > 0) new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
inst = new WebAssembly.Instance(mainMod, {
  ui: {
    "push-url"(p, l) { curLoc = readStr(p, l); calls.push(["push-url", curLoc]); },
    "replace-url"(p, l) { curLoc = readStr(p, l); calls.push(["replace-url", curLoc]); },
    location(retPtr) {
      calls.push(["location", curLoc]);
      const [p, l] = writeStr(curLoc);
      const dv = new DataView(inst.exports.memory.buffer);
      dv.setUint32(retPtr + 0, p, true);
      dv.setUint32(retPtr + 4, l, true);
    },
    focus(p, l) { calls.push(["focus", readStr(p, l)]); },
    blur(p, l) { calls.push(["blur", readStr(p, l)]); },
    "scroll-into-view"(p, l) { calls.push(["scroll-into-view", readStr(p, l)]); },
    "show-modal"(p, l) { calls.push(["show-modal", readStr(p, l)]); },
    "close-dialog"(p, l) { calls.push(["close-dialog", readStr(p, l)]); },
    "show-popover"(p, l) { calls.push(["show-popover", readStr(p, l)]); },
    "hide-popover"(p, l) { calls.push(["hide-popover", readStr(p, l)]); },
    "toggle-popover"(p, l) { calls.push(["toggle-popover", readStr(p, l)]); },
    swap(tP, tL, mode, hP, hL) { calls.push(["swap", readStr(tP, tL), mode, readStr(hP, hL)]); },
  },
});
function callEvent(id, payload) {
  const [iP, iL] = writeStr(id);
  const [pP, pL] = writeStr(payload);
  inst.exports["on-event"](iP, iL, pP, pL);
}
callEvent("route", JSON.stringify({ url: "/tasks?filter=open" }));
callEvent("overlay", JSON.stringify({ new_state: "open", old_state: "closed", open: true }));
callEvent("overlay", JSON.stringify({ new_state: "closed", old_state: "open", open: false }));
console.log(JSON.stringify(calls));
"##,
        );
        assert_eq!(
            out.trim(),
            concat!(
                r##"[["location","/start"],"##,
                r##"["push-url","/tasks?filter=open"],"##,
                r##"["replace-url","/tasks?filter=open&seen=1"],"##,
                r##"["swap","#main",0,"<p>/start->/tasks?filter=open</p><span id=\"badge\" data-smith-oob=\"inner:#badge\">7</span>"],"##,
                r##"["scroll-into-view","#main"],"##,
                r##"["show-modal","#dlg"],"##,
                r##"["focus","#dlg-input"],"##,
                r##"["show-popover","#tip"],"##,
                r##"["blur","#dlg-input"],"##,
                r##"["close-dialog","#dlg"],"##,
                r##"["hide-popover","#tip"],"##,
                r##"["toggle-popover","#tip"]]"##,
            )
        );
    }
}

fn component_std_ui_timers_storage_webauthn_and_clipboard_run_in_node() {
    let source = br##"use std.ui (
  IdbEvent,
  OnlineEvent,
  TimerEvent,
  Ui,
  WebAuthnEvent,
  cancel_animation_frame,
  clear_timeout,
  clipboard_write,
  dispatch_event,
  idb_delete,
  idb_get,
  idb_list,
  idb_set,
  is_online,
  request_animation_frame,
  set_timeout,
  storage_get,
  storage_remove,
  storage_set,
  swap,
  webauthn_create,
  webauthn_get,
)

pub fn on_event(id: str, payload: str) <Ui, Alloc> {
  match id {
    "boot" {
      tid = set_timeout(150, "on_timer", "")
      clear_timeout(tid)
      fid = request_animation_frame("on_frame", "")
      cancel_animation_frame(fid)
      prev = match storage_get("theme") {
        .some(v) { v }
        .none { "unset" }
      }
      storage_set("theme", "dark")
      cur = match storage_get("theme") {
        .some(v) { v }
        .none { "unset" }
      }
      storage_remove("theme")
      after = match storage_get("theme") {
        .some(v) { v }
        .none { "unset" }
      }
      idb_set("queue", "op1", "add:milk", "on_idb")
      idb_get("queue", "op1", "on_idb")
      idb_list("queue", "on_idb")
      idb_delete("queue", "op1", "on_idb")
      webauthn_create("\{\"challenge\":\"AQID\"\}", "on_passkey")
      webauthn_get("\{\"challenge\":\"BAUG\"\}", "on_passkey")
      clipboard_write("share-link")
      online = is_online()
      swap("#status", .inner, "{tid}:{fid}:{prev}->{cur}->{after}:{online}")
    }
    "on_timer" {
      _ = dispatch_event(payload) { ev: TimerEvent ->
        swap("#timer", .inner, "{ev.id}")
      }
    }
    "on_idb" {
      _ = dispatch_event(payload) { ev: IdbEvent ->
        swap("#idb", .inner, "{ev.ok}:{ev.store}:{ev.key}:{ev.value}:{ev.entries.size}")
      }
    }
    "on_passkey" {
      _ = dispatch_event(payload) { ev: WebAuthnEvent ->
        swap("#pk", .inner, "{ev.ok}:{ev.id}:{ev.client_data_json}:{ev.error}")
      }
    }
    "on_net" {
      _ = dispatch_event(payload) { ev: OnlineEvent ->
        swap("#net", .inner, "{ev.online}")
      }
    }
    _ { }
  }
}
"##;
    let compiled = compile_component(source).unwrap_or_else(|e| panic!("{e:?}"));
    assert!(compiled.bytes.starts_with(&COMPONENT_HEADER));
    for expected in [
        "set-timeout: func(ms: u32, action: string, payload: string) -> u32;",
        "clear-timeout: func(id: u32);",
        "request-animation-frame: func(action: string, payload: string) -> u32;",
        "cancel-animation-frame: func(id: u32);",
        "storage-get: func(key: string) -> option<string>;",
        "storage-set: func(key: string, value: string);",
        "storage-remove: func(key: string);",
        "idb-get: func(store: string, key: string, on-result: string);",
        "idb-set: func(store: string, key: string, value: string, on-result: string);",
        "idb-delete: func(store: string, key: string, on-result: string);",
        "idb-list: func(store: string, on-result: string);",
        "webauthn-create: func(options-json: string, on-result: string);",
        "webauthn-get: func(options-json: string, on-result: string);",
        "clipboard-write: func(text: string);",
        "is-online: func() -> bool;",
    ] {
        assert!(
            compiled.wit.contains(expected),
            "WIT missing `{expected}`:\n{}",
            compiled.wit
        );
    }

    let validated = validate_component(&compiled.bytes).expect("valid component binary");
    assert_eq!(validated.imports, vec!["ui"]);
    assert_eq!(validated.exports, vec!["on-event"]);

    if node() {
        let dir = folder("component_std_ui_browser_apis");
        for (i, core) in validated.core_modules.iter().enumerate() {
            std::fs::write(dir.join(format!("core_{i}.bin")), core).unwrap();
        }
        let out = run_node_script(
            &dir,
            r##"
const fs = require("fs");
const mainMod = new WebAssembly.Module(fs.readFileSync("core_0.bin"));
let inst;
const calls = [];
const ls = new Map();
let nextT = 10, nextF = 20;
const dec = new TextDecoder("utf-8");
const enc = new TextEncoder();
function readStr(p, l) {
  return dec.decode(new Uint8Array(inst.exports.memory.buffer, p, l));
}
function writeStr(s) {
  const bytes = enc.encode(s);
  const ptr = inst.exports.cabi_realloc(0, 0, 1, bytes.length);
  if (bytes.length > 0) new Uint8Array(inst.exports.memory.buffer, ptr, bytes.length).set(bytes);
  return [ptr, bytes.length];
}
inst = new WebAssembly.Instance(mainMod, {
  ui: {
    "set-timeout"(ms, aP, aL, pP, pL) { calls.push(["set-timeout", ms, readStr(aP, aL), readStr(pP, pL)]); return nextT++; },
    "clear-timeout"(id) { calls.push(["clear-timeout", id]); },
    "request-animation-frame"(aP, aL, pP, pL) { calls.push(["raf", readStr(aP, aL), readStr(pP, pL)]); return nextF++; },
    "cancel-animation-frame"(id) { calls.push(["cancel-raf", id]); },
    "storage-get"(kP, kL, retP) {
      const k = readStr(kP, kL);
      if (ls.has(k)) {
        const [p, l] = writeStr(ls.get(k));
        const dv = new DataView(inst.exports.memory.buffer);
        dv.setUint8(retP, 1);
        dv.setUint32(retP + 4, p, true);
        dv.setUint32(retP + 8, l, true);
      } else {
        const dv = new DataView(inst.exports.memory.buffer);
        dv.setUint8(retP, 0);
        dv.setUint32(retP + 4, 0, true);
        dv.setUint32(retP + 8, 0, true);
      }
    },
    "storage-set"(kP, kL, vP, vL) { ls.set(readStr(kP, kL), readStr(vP, vL)); },
    "storage-remove"(kP, kL) { ls.delete(readStr(kP, kL)); },
    "idb-get"(sP, sL, kP, kL, rP, rL) { calls.push(["idb-get", readStr(sP, sL), readStr(kP, kL), readStr(rP, rL)]); },
    "idb-set"(sP, sL, kP, kL, vP, vL, rP, rL) { calls.push(["idb-set", readStr(sP, sL), readStr(kP, kL), readStr(vP, vL), readStr(rP, rL)]); },
    "idb-delete"(sP, sL, kP, kL, rP, rL) { calls.push(["idb-delete", readStr(sP, sL), readStr(kP, kL), readStr(rP, rL)]); },
    "idb-list"(sP, sL, rP, rL) { calls.push(["idb-list", readStr(sP, sL), readStr(rP, rL)]); },
    "webauthn-create"(oP, oL, rP, rL) { calls.push(["webauthn-create", readStr(oP, oL), readStr(rP, rL)]); },
    "webauthn-get"(oP, oL, rP, rL) { calls.push(["webauthn-get", readStr(oP, oL), readStr(rP, rL)]); },
    "clipboard-write"(tP, tL) { calls.push(["clipboard-write", readStr(tP, tL)]); },
    "is-online"() { return 1; },
    swap(tP, tL, mode, hP, hL) { calls.push(["swap", readStr(tP, tL), mode, readStr(hP, hL)]); },
  },
});
function callEvent(id, payload) {
  const [iP, iL] = writeStr(id);
  const [pP, pL] = writeStr(payload);
  inst.exports["on-event"](iP, iL, pP, pL);
}
callEvent("boot", "");
callEvent("on_timer", JSON.stringify({ id: 10 }));
callEvent("on_idb", JSON.stringify({ ok: true, store: "queue", key: "op1", value: "add:milk", found: true, entries: [{ key: "op1", value: "add:milk" }], error: "" }));
callEvent("on_passkey", JSON.stringify({ ok: true, id: "cred1", raw_id: "AQ", client_data_json: "e30", attestation_object: "", authenticator_data: "", signature: "", user_handle: "", error: "" }));
callEvent("on_net", JSON.stringify({ online: false }));
console.log(JSON.stringify(calls));
"##,
        );
        assert_eq!(
            out.trim(),
            concat!(
                r##"[["set-timeout",150,"on_timer",""],"##,
                r##"["clear-timeout",10],"##,
                r##"["raf","on_frame",""],"##,
                r##"["cancel-raf",20],"##,
                r##"["idb-set","queue","op1","add:milk","on_idb"],"##,
                r##"["idb-get","queue","op1","on_idb"],"##,
                r##"["idb-list","queue","on_idb"],"##,
                r##"["idb-delete","queue","op1","on_idb"],"##,
                r##"["webauthn-create","{\"challenge\":\"AQID\"}","on_passkey"],"##,
                r##"["webauthn-get","{\"challenge\":\"BAUG\"}","on_passkey"],"##,
                r##"["clipboard-write","share-link"],"##,
                r##"["swap","#status",0,"10:20:unset->dark->unset:true"],"##,
                r##"["swap","#timer",0,"10"],"##,
                r##"["swap","#idb",0,"true:queue:op1:add:milk:1"],"##,
                r##"["swap","#pk",0,"true:cred1:e30:"],"##,
                r##"["swap","#net",0,"false"]]"##,
            )
        );
    }
}



