//! User builds skip re-proving embedded `std/` function bodies and loop
//! invariants while preserving identical executables, call-site `requires`
//! checks, full library checks, and full proof checking on project modules.

use smith::scalar;
use smith::target::Target;

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "embedded_std_skips_body_proofs_with_identical_executable",
        embedded_std_skips_body_proofs_with_identical_executable,
    ),
    (
        "user_requires_invariants_and_proof_fields_still_rejected",
        user_requires_invariants_and_proof_fields_still_rejected,
    ),
    (
        "std_library_check_catches_broken_proof_and_invariant",
        std_library_check_catches_broken_proof_and_invariant,
    ),
    (
        "non_embedded_project_modules_are_fully_proof_checked",
        non_embedded_project_modules_are_fully_proof_checked,
    ),
    (
        "with_module_override_is_proof_checked",
        with_module_override_is_proof_checked,
    ),
    (
        "user_proof_can_call_embedded_std_proof",
        user_proof_can_call_embedded_std_proof,
    ),
];

fn emit_scalar(program: scalar::Program, target: Target) -> Vec<u8> {
    let program = scalar::inline(scalar::tail(program));
    let program = scalar::trim(program);
    let program = scalar::thread(program);
    let program = scalar::fold(program);
    let program = scalar::common(program);
    let program = scalar::remove(program);
    target.emit_parts(&program).0
}

fn embedded_std_skips_body_proofs_with_identical_executable() {
    let source = b"\
use std.console (Console, print)
use std.map (Map, update)
use std.text (words)

fn main() <Console, Alloc> {
  mut counts: Map[str, Nat] = []
  loop w in words(\"alpha beta alpha\") {
    update(mut counts, w, 1, fn(n) { if n < 1000 { n + 1 } else { n } })
  }
  print(\"{counts.size}\")
}
";
    let target = Target::ALL[0];

    let before_embedded = smith::work::proofs();
    let embedded_bytes = smith::compile(source, target).expect("embedded std build succeeds");
    let embedded_proofs = smith::work::proofs() - before_embedded;

    let before_full = smith::work::proofs();
    let full_program = smith::lower_project(
        source,
        &[
            ("std.map", smith::library_text("map")),
            ("std.text", smith::library_text("text")),
        ],
    )
    .expect("non-embedded std build succeeds");
    let full_proofs = smith::work::proofs() - before_full;
    let full_bytes = emit_scalar(full_program, target);

    assert_eq!(
        embedded_bytes, full_bytes,
        "skipping embedded std body proofs changed emitted executable bytes"
    );
    assert!(
        embedded_proofs * 2 < full_proofs,
        "expected embedded std build to run far fewer arith proofs: embedded={embedded_proofs}, full={full_proofs}"
    );
}

fn user_requires_invariants_and_proof_fields_still_rejected() {
    // Violating a `requires` contract on a `std/` function (kernel-checked).
    let bad_std_requires = b"\
use std.html (link)

fn main() {
  _ = link(\"javascript:alert(1)\")
}
";
    let errors = smith::check(bad_std_requires).expect_err("bad std.html.link must be rejected");
    assert!(
        errors.iter().any(|e| e.message.contains("runs_no_code")),
        "expected runs_no_code failure, got: {errors:?}"
    );

    // Out-of-bounds slice in user code.
    let bad_slice = b"\
fn bad(s: str) -> str {
  s[0..10]
}

fn main() {
  _ = bad(\"hi\")
}
";
    assert!(
        smith::check(bad_slice).is_err(),
        "out-of-bounds slice must be rejected"
    );

    // Invalid range in user code.
    let bad_range = b"\
fn main() {
  mut total: Nat = 0
  loop i in 5..2 {
    total = total + 1
  }
}
";
    assert!(
        smith::check(bad_range).is_err(),
        "invalid range 5..2 must be rejected"
    );

    // Unproved user loop invariant.
    let bad_invariant = b"\
fn main() {
  mut n: Nat = 0
  loop i in 0..4
    invariant n == 0
  {
    n = n + 1
  }
}
";
    let errors = smith::check(bad_invariant).expect_err("broken user invariant must be rejected");
    assert!(
        errors.iter().any(|e| e.message.contains("invariant")),
        "expected invariant failure, got: {errors:?}"
    );

    // Unproved user proof field.
    let bad_proof_field = b"\
struct Positive {
  n: Int
  ok: n > 0 = arith
}

fn main() {
  _ = Positive(n: 0)
}
";
    let errors =
        smith::check(bad_proof_field).expect_err("broken user proof field must be rejected");
    assert!(
        errors.iter().any(|e| e.message.contains("ok")),
        "expected proof field failure naming `ok`, got: {errors:?}"
    );
}

fn std_library_check_catches_broken_proof_and_invariant() {
    let broken_index = "\
pub fn bad_index(xs: List[Int]) -> Int {
  xs[0]
}
";
    let errors = smith::check_library(&[("broken", broken_index)]);
    assert!(
        !errors.is_empty(),
        "check_library must catch unproven indexing in a std module"
    );

    let broken_invariant = "\
pub fn bad_loop() -> Nat {
  mut n: Nat = 0
  loop i in 0..4
    invariant n == 0
  {
    n = n + 1
  }
  n
}
";
    let errors = smith::check_library(&[("broken", broken_invariant)]);
    assert!(
        errors.iter().any(|e| e.message.contains("invariant")),
        "check_library must catch broken loop invariant in a std module, got: {errors:?}"
    );
}

fn non_embedded_project_modules_are_fully_proof_checked() {
    let main_src = b"\
use helper (bad)

fn main() {
  _ = bad([1, 2])
}
";
    let broken_index = "\
pub fn bad(xs: List[Int]) -> Int {
  xs[5]
}
";
    assert!(
        smith::lower_project(main_src, &[("helper", broken_index)]).is_err(),
        "non-embedded project module with unproven indexing must be rejected"
    );

    let main_inv = b"\
use helper (bad_loop)

fn main() {
  _ = bad_loop()
}
";
    let broken_invariant = "\
pub fn bad_loop() -> Nat {
  mut n: Nat = 0
  loop i in 0..4
    invariant n == 0
  {
    n = n + 1
  }
  n
}
";
    let errors = smith::lower_project(main_inv, &[("helper", broken_invariant)])
        .expect_err("non-embedded project module with broken invariant must be rejected");
    assert!(
        errors.iter().any(|e| e.message.contains("invariant")),
        "expected invariant failure in project module, got: {errors:?}"
    );
}

fn with_module_override_is_proof_checked() {
    let main_inv = b"\
use std.base64 (bad_loop)

fn main() {
  _ = bad_loop()
}
";
    let broken_invariant = "\
pub fn bad_loop() -> Nat {
  mut n: Nat = 0
  loop i in 0..4
    invariant n == 0
  {
    n = n + 1
  }
  n
}
";
    let errors = smith::check_with_module(main_inv, "base64", broken_invariant)
        .expect_err("module replaced via with_module with broken invariant must be rejected");
    assert!(
        errors.iter().any(|e| e.message.contains("invariant")),
        "expected invariant failure in with_module override, got: {errors:?}"
    );

    let main_index = b"\
use std.base64 (bad_index)

fn main() {
  _ = bad_index([1, 2])
}
";
    let broken_index = "\
pub fn bad_index(xs: List[Int]) -> Int {
  xs[5]
}
";
    assert!(
        smith::check_with_module(main_index, "base64", broken_index).is_err(),
        "module replaced via with_module with unproven indexing must be rejected"
    );
}

fn user_proof_can_call_embedded_std_proof() {
    let embedded_std = "\
pub fn double(n: Byte) -> Int {
  n + n
}

pub fn double_is_add(n: Byte) -> double(n) == n + n {
  opened = unfold(double(n))
  arith(opened)
}
";
    let good_user = b"\
use std.lemmas (double, double_is_add)

fn user_proof(x: Byte) -> double(x) == 2 * x {
  p = double_is_add(x)
  arith(p)
}

fn main() {}
";
    smith::check_in_embedded(good_user, &[("lemmas", embedded_std)])
        .expect("user proof calling an embedded std proof function must succeed");

    let bad_user = b"\
use std.lemmas (double, double_is_add)

fn user_proof(x: Byte) -> double(x) == 3 * x {
  p = double_is_add(x)
  arith(p)
}

fn main() {}
";
    assert!(
        smith::check_in_embedded(bad_user, &[("lemmas", embedded_std)]).is_err(),
        "broken user proof calling an embedded std proof function must still be rejected"
    );
}
