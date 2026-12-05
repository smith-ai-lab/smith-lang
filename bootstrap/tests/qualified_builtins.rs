//! Calling compiler-built library functions and items through their module
//! qualifier (`list.freeze`, `list.push`, `list.append`, `int.wrapping_*`,
//! `int.narrow`, `int.clamp`, `bits.*`, `float.*`, etc.).

use smith::{check, compile, lower, lower_project};

use crate::Test;
use crate::targets::any;

pub const ONCE: &[Test] = &[
    (
        "list_builtins_through_module_match_direct_imports",
        list_builtins_through_module_match_direct_imports,
    ),
    (
        "int_bits_float_builtins_through_module_match_direct_imports",
        int_bits_float_builtins_through_module_match_direct_imports,
    ),
    (
        "qualified_builtins_enforce_effects_ownership_mut_and_arith_proofs",
        qualified_builtins_enforce_effects_ownership_mut_and_arith_proofs,
    ),
    (
        "qualified_builtins_work_in_project_modules",
        qualified_builtins_work_in_project_modules,
    ),
];

fn printed(program: &smith::scalar::Program) -> Vec<u8> {
    smith::scalar::run(program).stdout
}

fn assert_same_program(qualified: &str, direct: &str, expected: &[u8]) {
    let prog_q = lower(qualified.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{qualified}"));
    let prog_d = lower(direct.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{direct}"));
    assert_eq!(printed(&prog_q), expected, "qualified output mismatch");
    assert_eq!(printed(&prog_d), expected, "direct output mismatch");
    let target = any();
    let bytes_q = compile(qualified.as_bytes(), target)
        .unwrap_or_else(|e| panic!("{e:?}\n{qualified}"));
    let bytes_d =
        compile(direct.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}\n{direct}"));
    assert_eq!(
        bytes_q, bytes_d,
        "qualified builtin call produced different executable bytes than direct import"
    );
}

/// `use std (list)` (and `use std.list` / `use std.list as l`) calling
/// `list.push`, `list.append`, `list.copy`, and `list.freeze` compiles to the
/// exact same executable bytes and output as direct imports, and `list.append`
/// coexists with `text.append` in the same file.
fn list_builtins_through_module_match_direct_imports() {
    let qualified = "\
use std (list, text)
use std.console (Console, print)

fn main() <Console, Alloc> {
  mut xs: List[i32] = []
  list.push(mut xs, 10)
  list.push(mut xs, 20)
  ys = list.copy(xs)
  list.append(mut xs, ys)
  s = list.freeze(take xs)
  mut t = text.new()
  text.append(mut t, \"len=\")
  done = text.finish(take t)
  if s.size >= 4 {
    print(\"{done}{s.size}:{s[0]},{s[3]}\")
  }
}
";
    let direct = "\
use std.console (Console, print)
use std.list (append, copy, freeze, push)
use std.text (append as text_append, finish, new)

fn main() <Console, Alloc> {
  mut xs: List[i32] = []
  push(mut xs, 10)
  push(mut xs, 20)
  ys = copy(xs)
  append(mut xs, ys)
  s = freeze(take xs)
  mut t = new()
  text_append(mut t, \"len=\")
  done = finish(take t)
  if s.size >= 4 {
    print(\"{done}{s.size}:{s[0]},{s[3]}\")
  }
}
";
    assert_same_program(qualified, direct, b"len=4:10,20\n");

    // Also test `use std.list as l` alias.
    let aliased = "\
use std.console (Console, print)
use std.list as l

fn main() <Console, Alloc> {
  mut xs: List[i32] = []
  l.push(mut xs, 7)
  s = l.freeze(take xs)
  if s.size >= 1 {
    print(\"{s.size}:{s[0]}\")
  }
}
";
    let direct_simple = "\
use std.console (Console, print)
use std.list (freeze, push)

fn main() <Console, Alloc> {
  mut xs: List[i32] = []
  push(mut xs, 7)
  s = freeze(take xs)
  if s.size >= 1 {
    print(\"{s.size}:{s[0]}\")
  }
}
";
    assert_same_program(aliased, direct_simple, b"1:7\n");
}

/// Every compiler-built function in `std.int`, `std.bits`, and `std.float`
/// (plus `bits.Bits` and `text.Utf8Error`) called through its module qualifier
/// produces the exact same output and executable bytes as direct imports.
fn int_bits_float_builtins_through_module_match_direct_imports() {
    let qualified = "\
use std (bits, float, int, list, text)
use std.console (Console, print)

fn mask[T: bits.Bits](x: T, m: T) -> T {
  bits.bit_and(x, m)
}

fn err_at(e: text.Utf8Error) -> Nat {
  e.at
}

fn check_utf8(s: Slice[Byte]) -> Nat {
  match text.from_utf8(s) {
    .ok(_) { 0 }
    .err(e) { err_at(e) }
  }
}

fn main() <Console, Alloc> {
  a: u8 = 200
  b: u8 = 100
  wa = int.wrapping_add(a, b)
  ws = int.wrapping_sub(b, a)
  wm = int.wrapping_mul(a, 2)
  wd = int.wrapping_div(a, 3)
  wr = int.wrapping_rem(a, 3)
  wsl = int.wrapping_shift_left(a, 1)
  sa = int.saturating_add(a, b)
  ss = int.saturating_sub(b, a)
  sm = int.saturating_mul(a, 2)
  n_opt: Option[u8] = int.narrow(300)
  n_val = match n_opt {
    .some(v) { v }
    .none { 0 }
  }
  cl: u8 = int.clamp(300)

  ba = bits.bit_and(a, 15)
  bo = bits.bit_or(ba, 16)
  bx = bits.bit_xor(bo, 3)
  bn = bits.bit_not(bx)
  sl = bits.shift_left(ba, 2)
  sr = bits.shift_right(a, 4)
  mk = mask(a, 7)

  f: f64 = 9.0
  fs = float.sqrt(f)
  fe = float.exp(0.0)
  fl = float.ln(1.0)
  fsin = float.sin(0.0)
  fcos = float.cos(0.0)
  ffl = float.floor(2.7)
  fce = float.ceil(2.1)
  ftr = float.trunc(2.9)
  fro = float.round(2.6)
  fsum: i32 = int.clamp(fs + fe + fl + fsin + fcos + ffl + fce + ftr + fro)

  mut raw: List[Byte] = []
  list.push(mut raw, 255)
  bad_at = check_utf8(list.freeze(take raw))

  print(\"{wa},{ws},{wm},{wd},{wr},{wsl},{sa},{ss},{sm},{n_val},{cl}|{ba},{bo},{bx},{bn},{sl},{sr},{mk}|{fsum}|{bad_at}\")
}
";
    let direct = "\
use std.bits (Bits, bit_and, bit_not, bit_or, bit_xor, shift_left, shift_right)
use std.console (Console, print)
use std.float (ceil, cos, exp, floor, ln, round, sin, sqrt, trunc)
use std.int (clamp, narrow, saturating_add, saturating_mul, saturating_sub, wrapping_add, wrapping_div, wrapping_mul, wrapping_rem, wrapping_shift_left, wrapping_sub)
use std.list (freeze, push)
use std.text (Utf8Error, from_utf8)

fn mask[T: Bits](x: T, m: T) -> T {
  bit_and(x, m)
}

fn err_at(e: Utf8Error) -> Nat {
  e.at
}

fn check_utf8(s: Slice[Byte]) -> Nat {
  match from_utf8(s) {
    .ok(_) { 0 }
    .err(e) { err_at(e) }
  }
}

fn main() <Console, Alloc> {
  a: u8 = 200
  b: u8 = 100
  wa = wrapping_add(a, b)
  ws = wrapping_sub(b, a)
  wm = wrapping_mul(a, 2)
  wd = wrapping_div(a, 3)
  wr = wrapping_rem(a, 3)
  wsl = wrapping_shift_left(a, 1)
  sa = saturating_add(a, b)
  ss = saturating_sub(b, a)
  sm = saturating_mul(a, 2)
  n_opt: Option[u8] = narrow(300)
  n_val = match n_opt {
    .some(v) { v }
    .none { 0 }
  }
  cl: u8 = clamp(300)

  ba = bit_and(a, 15)
  bo = bit_or(ba, 16)
  bx = bit_xor(bo, 3)
  bn = bit_not(bx)
  sl = shift_left(ba, 2)
  sr = shift_right(a, 4)
  mk = mask(a, 7)

  f: f64 = 9.0
  fs = sqrt(f)
  fe = exp(0.0)
  fl = ln(1.0)
  fsin = sin(0.0)
  fcos = cos(0.0)
  ffl = floor(2.7)
  fce = ceil(2.1)
  ftr = trunc(2.9)
  fro = round(2.6)
  fsum: i32 = clamp(fs + fe + fl + fsin + fcos + ffl + fce + ftr + fro)

  mut raw: List[Byte] = []
  push(mut raw, 255)
  bad_at = check_utf8(freeze(take raw))

  print(\"{wa},{ws},{wm},{wd},{wr},{wsl},{sa},{ss},{sm},{n_val},{cl}|{ba},{bo},{bx},{bn},{sl},{sr},{mk}|{fsum}|{bad_at}\")
}
";
    assert_same_program(
        qualified,
        direct,
        b"44,156,144,66,2,144,255,0,255,0,255|8,24,27,228,32,12,0|15|0\n",
    );
}

/// Qualified calls to compiler-built functions enforce the same effect,
/// ownership (`take`), `mut`, and `arith` proof rules as direct imports, and
/// do not leak internal `@std.*` names in diagnostics.
fn qualified_builtins_enforce_effects_ownership_mut_and_arith_proofs() {
    let assert_refused = |source: &str, mention: &str| {
        let errors = check(source.as_bytes()).expect_err(&format!("expected refusal:\n{source}"));
        assert!(
            errors.iter().any(|e| e.message.contains(mention)),
            "expected `{mention}` in {errors:?} for:\n{source}"
        );
        for e in &errors {
            assert!(
                !e.message.contains("@std."),
                "diagnostic leaked internal name: {e:?}"
            );
        }
    };

    // Missing `<Alloc>` on `list.push`.
    assert_refused(
        "use std (list)\nfn main() {\n  mut xs: List[i32] = []\n  list.push(mut xs, 1)\n}\n",
        "Alloc",
    );

    // Missing `<Alloc>` on `list.append`.
    assert_refused(
        "use std (list)\nfn f(ys: List[i32]) {\n  mut xs: List[i32] = []\n  list.append(mut xs, ys)\n}\nfn main() {\n  f([])\n}\n",
        "Alloc",
    );

    // Missing `mut` on `list.push`.
    assert_refused(
        "use std (list)\nfn main() <Alloc> {\n  mut xs: List[i32] = []\n  list.push(xs, 1)\n}\n",
        "mut",
    );

    // Missing `take` on `list.freeze`.
    assert_refused(
        "use std (list)\nfn f(xs: List[i32]) -> Slice[i32] {\n  list.freeze(xs)\n}\nfn main() {\n  _ = f([])\n}\n",
        "take",
    );

    // Use after `list.freeze(take xs)`.
    assert_refused(
        "use std (list)\nfn f(xs: take List[i32]) -> Nat {\n  s = list.freeze(take xs)\n  xs.size + s.size\n}\nfn main() {\n  _ = f([])\n}\n",
        "xs",
    );

    // Unproven non-zero divisor on `int.wrapping_div`.
    assert_refused(
        "use std (int)\nfn f(a: u8, b: u8) -> u8 {\n  int.wrapping_div(a, b)\n}\nfn main() {\n  _ = f(10, 2)\n}\n",
        "0",
    );

    // Unproven shift amount on `bits.shift_left`.
    assert_refused(
        "use std (bits)\nfn f(a: u8, by: Byte) -> u8 {\n  bits.shift_left(a, by)\n}\nfn main() {\n  _ = f(1, 2)\n}\n",
        "shift",
    );

    // Missing expected type on `int.narrow`.
    assert_refused(
        "use std (int)\nfn main() {\n  _ = int.narrow(10)\n}\n",
        "narrow",
    );

    // Positive proof checks: `bits.bit_and(x, 15)` proves range `0..16`, and
    // `list.freeze(take xs)` proves `s.size == xs.size`.
    let proofs = "\
use std (bits, list)
use std.console (Console, print)

fn nibble(x: u32) -> 0..16 {
  bits.bit_and(x, 15)
}

fn first_frozen(xs: take List[i32]) -> i32
  requires xs.size > 0
{
  s = list.freeze(take xs)
  s[0]
}

fn main() <Console, Alloc> {
  print(\"{nibble(99)}:{first_frozen([42])}\")
}
";
    let prog = lower(proofs.as_bytes()).unwrap_or_else(|e| panic!("{e:?}\n{proofs}"));
    assert_eq!(printed(&prog), b"3:42\n");
}

/// Qualified calls to compiler-built stdlib functions work inside project
/// modules as well as the entry file.
fn qualified_builtins_work_in_project_modules() {
    let helper = "\
use std (bits, int, list)

pub fn build(a: u8, b: u8) -> Slice[u8] <Alloc> {
  mut xs: List[u8] = []
  list.push(mut xs, int.wrapping_add(a, b))
  list.push(mut xs, bits.bit_and(a, 15))
  list.freeze(take xs)
}
";
    let main = "\
use util (build)
use std.console (Console, print)

fn main() <Console, Alloc> {
  s = build(200, 100)
  if s.size >= 2 {
    print(\"{s.size}:{s[0]},{s[1]}\")
  }
}
";
    let files = [("util", helper)];
    let prog = lower_project(main.as_bytes(), &files).unwrap_or_else(|e| panic!("{e:?}"));
    assert_eq!(printed(&prog), b"2:44,8\n");
}
