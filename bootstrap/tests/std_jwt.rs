//! `std.jwt`: `verify` for HS256 and ES256 (P-256 JWK / JWK Set), giving the
//! claims of a token only when its encoding, JSON, algorithm, key, signature,
//! time window, issuer, and audience are all right, with constant-time HMAC
//! comparison and unforgeable `Claims`.

use std::collections::HashSet;

use smith::scalar::{self, End, Op, Program, Value, passes};
use smith::target::Target;
use smith::{check, lower};

use crate::Test;
use crate::machine_code::{self, Kind, Machine};
use crate::sha256;

pub const ONCE: &[Test] = &[
    (
        "jwt_valid_token_verifies_under_custom_time_handler",
        jwt_valid_token_verifies_under_custom_time_handler,
    ),
    (
        "jwt_single_field_tampering_gives_exact_error_and_no_claims",
        jwt_single_field_tampering_gives_exact_error_and_no_claims,
    ),
    (
        "jwt_audience_list_matches_member_and_rejects_missing",
        jwt_audience_list_matches_member_and_rejects_missing,
    ),
    (
        "jwt_verify_compares_signature_in_constant_time",
        jwt_verify_compares_signature_in_constant_time,
    ),
    (
        "jwt_claims_cannot_be_constructed_or_mutated_outside_module",
        jwt_claims_cannot_be_constructed_or_mutated_outside_module,
    ),
    (
        "jwt_es256_valid_token_verifies_under_custom_time_handler",
        jwt_es256_valid_token_verifies_under_custom_time_handler,
    ),
    (
        "jwt_es256_tampering_and_bad_jwk_give_exact_error_and_no_claims",
        jwt_es256_tampering_and_bad_jwk_give_exact_error_and_no_claims,
    ),
];

fn unhex(s: &str) -> Vec<u8> {
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn reference_hmac_sha256(key: &[u8], data: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let hashed = unhex(&sha256::hex(key));
        key_block[..32].copy_from_slice(&hashed);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }
    let mut inner = Vec::with_capacity(64 + data.len());
    for &b in &key_block {
        inner.push(b ^ 0x36);
    }
    inner.extend_from_slice(data);
    let inner_hash = unhex(&sha256::hex(&inner));

    let mut outer = Vec::with_capacity(96);
    for &b in &key_block {
        outer.push(b ^ 0x5c);
    }
    outer.extend_from_slice(&inner_hash);
    let digest = unhex(&sha256::hex(&outer));
    digest.try_into().unwrap()
}

fn base64url_encode(bytes: &[u8]) -> String {
    const TABLE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::with_capacity((bytes.len() * 4).div_ceil(3));
    let mut i = 0;
    while i + 3 <= bytes.len() {
        let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8) | (bytes[i + 2] as u32);
        out.push(TABLE[((n >> 18) & 63) as usize] as char);
        out.push(TABLE[((n >> 12) & 63) as usize] as char);
        out.push(TABLE[((n >> 6) & 63) as usize] as char);
        out.push(TABLE[(n & 63) as usize] as char);
        i += 3;
    }
    match bytes.len() - i {
        1 => {
            let n = (bytes[i] as u32) << 16;
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
        }
        2 => {
            let n = ((bytes[i] as u32) << 16) | ((bytes[i + 1] as u32) << 8);
            out.push(TABLE[((n >> 18) & 63) as usize] as char);
            out.push(TABLE[((n >> 12) & 63) as usize] as char);
            out.push(TABLE[((n >> 6) & 63) as usize] as char);
        }
        _ => {}
    }
    out
}

fn sign_token(header: &str, payload: &str, key: &[u8]) -> String {
    let h = base64url_encode(header.as_bytes());
    let p = base64url_encode(payload.as_bytes());
    let signing_input = format!("{h}.{p}");
    let sig = reference_hmac_sha256(key, signing_input.as_bytes());
    let s = base64url_encode(&sig);
    format!("{signing_input}.{s}")
}

fn smith_string_literal(s: &str) -> String {
    let mut out = String::with_capacity(s.len() + 2);
    out.push('"');
    for ch in s.chars() {
        match ch {
            '\\' => out.push_str("\\\\"),
            '"' => out.push_str("\\\""),
            '{' => out.push_str("\\{"),
            '}' => out.push_str("\\}"),
            '\n' => out.push_str("\\n"),
            '\r' => out.push_str("\\r"),
            '\t' => out.push_str("\\t"),
            c => out.push(c),
        }
    }
    out.push('"');
    out
}

fn run_output(source: &str) -> String {
    let program = passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!("expected program to compile, got errors:\n{e:#?}\n\n{source}")
    }));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "program failed:\n{source}");
    String::from_utf8(out.stdout).expect("utf-8 stdout")
}

/// A valid HS256 token verifies under a custom `Time` handler to its exact
/// `subject`, `scopes`, and `expires` (`Instant`), both with and without
/// `nbf` and `scope`.
fn jwt_valid_token_verifies_under_custom_time_handler() {
    let key = b"super-secret-hs256-signing-key-32b";
    let header = r#"{"alg":"HS256","typ":"JWT"}"#;
    let tok_full = sign_token(
        header,
        r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000000,"scope":"notes:read notes:write"}"#,
        key,
    );
    let tok_minimal = sign_token(
        r#"{"alg":"HS256"}"#,
        r#"{"sub":"anon","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700000001}"#,
        key,
    );
    let tok_empty_scope = sign_token(
        header,
        r#"{"sub":"empty-scope","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700001000,"scope":""}"#,
        key,
    );

    let source = format!(
        r#"use std.console (Console, print)
use std.jwt (Claims, JwtError, Key, verify)
use std.secret (secret)
use std.time (Instant, Time, instant, since_1970)

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn show(res: Result[Claims, JwtError]) <Console, Alloc> {{
  match res {{
    .ok(c) {{
      print("ok:{{c.subject}}:{{c.scopes.size}}:{{since_1970(c.expires)}}")
      loop s in c.scopes {{
        print("scope:{{s}}")
      }}
    }}
    .err(e) {{
      print("err:{{e}}")
    }}
  }}
}}

fn main() <Console, Alloc> {{
  key = Key.hmac(secret("super-secret-hs256-signing-key-32b".bytes))
  with fixed_time(instant(1700000000000))
  show(verify({tok_full}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({tok_minimal}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({tok_empty_scope}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
}}
"#,
        tok_full = smith_string_literal(&tok_full),
        tok_minimal = smith_string_literal(&tok_minimal),
        tok_empty_scope = smith_string_literal(&tok_empty_scope),
    );

    assert_eq!(
        run_output(&source),
        "ok:user-42:2:1700003600000\n\
         scope:notes:read\n\
         scope:notes:write\n\
         ok:anon:0:1700000001000\n\
         ok:empty-scope:0:1700001000000\n"
    );
}

/// Every single-field tampering or malformed input returns the exact matching
/// `JwtError` and no claims.
fn jwt_single_field_tampering_gives_exact_error_and_no_claims() {
    let key = b"super-secret-hs256-signing-key-32b";
    let valid_header = r#"{"alg":"HS256","typ":"JWT"}"#;
    let valid_payload = r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000000,"scope":"notes:read"}"#;
    let valid_token = sign_token(valid_header, valid_payload, key);

    // 1. Flip one byte in the decoded signature.
    let parts: Vec<&str> = valid_token.split('.').collect();
    let mut sig = reference_hmac_sha256(key, format!("{}.{}", parts[0], parts[1]).as_bytes());
    sig[15] ^= 0x01;
    let bad_sig_flip = format!("{}.{}.{}", parts[0], parts[1], base64url_encode(&sig));
    let bad_sig_short = format!("{}.{}.{}", parts[0], parts[1], base64url_encode(&sig[..16]));

    // 2. Wrong algorithm: "none", "RS256", "bogus" (both unsigned/original-sig and re-signed).
    let alg_none = sign_token(r#"{"alg":"none","typ":"JWT"}"#, valid_payload, key);
    let alg_rs256 = sign_token(r#"{"alg":"RS256","typ":"JWT"}"#, valid_payload, key);
    let alg_bogus = sign_token(r#"{"alg":"bogus"}"#, valid_payload, key);

    // 3. Wrong issuer / missing issuer.
    let wrong_iss = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://evil.example.com","aud":"https://notes.example.com","exp":1700003600}"#,
        key,
    );
    let missing_iss = sign_token(
        valid_header,
        r#"{"sub":"user-42","aud":"https://notes.example.com","exp":1700003600}"#,
        key,
    );

    // 4. Wrong audience / missing audience.
    let wrong_aud = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://other.example.com","exp":1700003600}"#,
        key,
    );
    let missing_aud = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://login.example.com","exp":1700003600}"#,
        key,
    );

    // 5. Expired token (exp in past, and exp == now).
    let expired_past = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1699999999}"#,
        key,
    );
    let expired_exact = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700000000}"#,
        key,
    );

    // 6. Not yet valid (nbf in future).
    let early_nbf = sign_token(
        valid_header,
        r#"{"sub":"user-42","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000001}"#,
        key,
    );

    // 7. Malformed: wrong dot count, invalid base64url, non-JSON header/claims.
    let no_dots = "notajwt".to_string();
    let one_dot = format!("{}.{}", parts[0], parts[1]);
    let three_dots = format!("{valid_token}.extra");
    let bad_b64_header = format!("!!!.{}.{}", parts[1], parts[2]);
    let bad_b64_payload = format!("{}.a+b/c=.{}", parts[0], parts[2]);
    let bad_b64_sig = format!("{}.{}.bad=sig", parts[0], parts[1]);
    let non_json_header = sign_token("not json at all", valid_payload, key);
    let non_json_claims = sign_token(valid_header, "{broken json", key);
    let missing_alg_header = sign_token(r#"{"typ":"JWT"}"#, valid_payload, key);

    let cases: &[(&str, &str, &str)] = &[
        ("sig_flip", &bad_sig_flip, "signature"),
        ("sig_short", &bad_sig_short, "signature"),
        ("alg_none", &alg_none, "algorithm"),
        ("alg_rs256", &alg_rs256, "algorithm"),
        ("alg_bogus", &alg_bogus, "algorithm"),
        ("wrong_iss", &wrong_iss, "issuer"),
        ("missing_iss", &missing_iss, "issuer"),
        ("wrong_aud", &wrong_aud, "audience"),
        ("missing_aud", &missing_aud, "audience"),
        ("expired_past", &expired_past, "expired"),
        ("expired_exact", &expired_exact, "expired"),
        ("early_nbf", &early_nbf, "early"),
        ("no_dots", &no_dots, "malformed"),
        ("one_dot", &one_dot, "malformed"),
        ("three_dots", &three_dots, "malformed"),
        ("bad_b64_header", &bad_b64_header, "malformed"),
        ("bad_b64_payload", &bad_b64_payload, "malformed"),
        ("bad_b64_sig", &bad_b64_sig, "malformed"),
        ("non_json_header", &non_json_header, "malformed"),
        ("non_json_claims", &non_json_claims, "malformed"),
        ("missing_alg_header", &missing_alg_header, "malformed"),
    ];

    let mut checks = String::new();
    let mut expected = String::new();
    for (name, tok, err_name) in cases {
        checks += &format!(
            "  report({name}, verify({tok}, key, issuer: \"https://login.example.com\", audience: \"https://notes.example.com\"))\n",
            name = smith_string_literal(name),
            tok = smith_string_literal(tok),
        );
        expected += &format!("{name}:{err_name}\n");
    }

    let source = format!(
        r#"use std.console (Console, print)
use std.jwt (Claims, JwtError, Key, verify)
use std.secret (secret)
use std.time (Instant, Time, instant)

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn tag(e: JwtError) -> str {{
  match e {{
    .malformed {{ "malformed" }}
    .key {{ "key" }}
    .algorithm {{ "algorithm" }}
    .signature {{ "signature" }}
    .expired {{ "expired" }}
    .early {{ "early" }}
    .issuer {{ "issuer" }}
    .audience {{ "audience" }}
  }}
}}

fn report(name: str, res: Result[Claims, JwtError]) <Console, Alloc> {{
  match res {{
    .ok(_) {{ print("{{name}}:ok") }}
    .err(e) {{ print("{{name}}:{{tag(e)}}") }}
  }}
}}

fn main() <Console, Alloc> {{
  key = Key.hmac(secret("super-secret-hs256-signing-key-32b".bytes))
  with fixed_time(instant(1700000000000))
{checks}}}
"#
    );

    assert_eq!(run_output(&source), expected);
}

/// An `aud` claim that is a JSON array matches when any element equals the
/// expected audience, fails with `.audience` when none matches, and fails with
/// `.malformed` when `aud` is neither a string nor an array of strings.
fn jwt_audience_list_matches_member_and_rejects_missing() {
    let key = b"aud-test-key";
    let header = r#"{"alg":"HS256"}"#;

    let aud_list_match = sign_token(
        header,
        r#"{"sub":"u1","iss":"https://login.example.com","aud":["https://other.example.com","https://notes.example.com","https://third.example.com"],"exp":1700003600}"#,
        key,
    );
    let aud_list_miss = sign_token(
        header,
        r#"{"sub":"u1","iss":"https://login.example.com","aud":["https://a.example.com","https://b.example.com"],"exp":1700003600}"#,
        key,
    );
    let aud_list_empty = sign_token(
        header,
        r#"{"sub":"u1","iss":"https://login.example.com","aud":[],"exp":1700003600}"#,
        key,
    );
    let aud_bad_type = sign_token(
        header,
        r#"{"sub":"u1","iss":"https://login.example.com","aud":123,"exp":1700003600}"#,
        key,
    );

    let source = format!(
        r#"use std.console (Console, print)
use std.jwt (Claims, JwtError, Key, verify)
use std.secret (secret)
use std.time (Instant, Time, instant)

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn show(res: Result[Claims, JwtError]) <Console, Alloc> {{
  match res {{
    .ok(c) {{ print("ok:{{c.subject}}") }}
    .err(.audience) {{ print("err:audience") }}
    .err(.malformed) {{ print("err:malformed") }}
    .err(e) {{ print("err:{{e}}") }}
  }}
}}

fn main() <Console, Alloc> {{
  key = Key.hmac(secret("aud-test-key".bytes))
  with fixed_time(instant(1700000000000))
  show(verify({aud_list_match}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({aud_list_miss}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({aud_list_empty}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({aud_bad_type}, key, issuer: "https://login.example.com", audience: "https://notes.example.com"))
}}
"#,
        aud_list_match = smith_string_literal(&aud_list_match),
        aud_list_miss = smith_string_literal(&aud_list_miss),
        aud_list_empty = smith_string_literal(&aud_list_empty),
        aud_bad_type = smith_string_literal(&aud_bad_type),
    );

    assert_eq!(
        run_output(&source),
        "ok:u1\nerr:audience\nerr:audience\nerr:malformed\n"
    );
}

/// Checks via forward dataflow over the optimized scalar IR of a `verify`
/// program that:
/// 1. `secret: true` instructions are preserved through `passes()`.
/// 2. No `Op::Load` or `Op::Store` address anywhere depends on a secret value.
/// 3. Across the entire program, at most one `End::Switch` depends on a secret
///    value — the single `reveal(is_zero(diff))` pass/fail branch in `verify`
///    whose condition comes directly from a `secret: true` `Op::Compare` — and
///    no secret-dependent branch exists anywhere inside `hmac_sha256` or the
///    32-byte comparison loop.
fn assert_verify_secret_discipline(label: &str, program: &Program) {
    let mut secret_ops = 0usize;
    let mut secret_funcs = 0usize;
    let mut secret_switches = 0usize;

    for (fi, func) in program.functions.iter().enumerate() {
        let mut func_secret_ops = 0usize;
        let mut tainted: HashSet<Value> = HashSet::new();
        let mut tainted_frames: HashSet<Value> = HashSet::new();
        let mut secret_compare_results: HashSet<Value> = HashSet::new();
        let mut changed = true;
        while changed {
            changed = false;
            for block in &func.blocks {
                for insn in &block.instructions {
                    if insn.op.is_secret() {
                        func_secret_ops += 1;
                        if matches!(insn.op, Op::Compare { secret: true, .. }) {
                            for &r in &insn.results {
                                secret_compare_results.insert(r);
                            }
                        }
                    }
                    let is_tainted = insn.op.is_secret()
                        || match &insn.op {
                            Op::Binary { a, b, .. } | Op::Compare { a, b, .. } => {
                                tainted.contains(a) || tainted.contains(b)
                            }
                            Op::Widen { value, .. } | Op::Narrow(value) => tainted.contains(value),
                            Op::Choose {
                                on,
                                then,
                                otherwise,
                                ..
                            } => {
                                tainted.contains(on)
                                    || tainted.contains(then)
                                    || tainted.contains(otherwise)
                            }
                            Op::Load { address, .. } => {
                                assert!(
                                    !tainted.contains(address),
                                    "`{label}`: Op::Load address depends on a secret in fn {fi}"
                                );
                                tainted_frames.contains(address)
                            }
                            Op::Store { address, value, .. } => {
                                assert!(
                                    !tainted.contains(address),
                                    "`{label}`: Op::Store address depends on a secret in fn {fi}"
                                );
                                if tainted.contains(value) && tainted_frames.insert(*address) {
                                    changed = true;
                                }
                                false
                            }
                            _ => false,
                        };
                    if is_tainted {
                        for &r in &insn.results {
                            if tainted.insert(r) {
                                changed = true;
                            }
                        }
                    }
                }
                match &block.end {
                    End::Switch { jumps, .. } => {
                        for jump in jumps {
                            for (arg, param) in
                                jump.args.iter().zip(&func.blocks[jump.block].params)
                            {
                                if tainted.contains(arg) && tainted.insert(*param) {
                                    changed = true;
                                }
                            }
                        }
                    }
                    End::Jump(jump) => {
                        for (arg, param) in jump.args.iter().zip(&func.blocks[jump.block].params) {
                            if tainted.contains(arg) && tainted.insert(*param) {
                                changed = true;
                            }
                        }
                    }
                    End::Return(_) => {}
                }
            }
        }
        // After reaching fixed point, check every `End::Switch` in this function.
        for block in &func.blocks {
            if let End::Switch { on, .. } = &block.end
                && tainted.contains(on)
            {
                assert!(
                    secret_compare_results.contains(on),
                    "`{label}`: End::Switch in fn {fi} depends on a secret value other than `is_zero(diff)`"
                );
                secret_switches += 1;
            }
        }
        if func_secret_ops > 0 {
            secret_funcs += 1;
            secret_ops += func_secret_ops;
        }
    }

    assert!(
        secret_ops > 0 && secret_funcs > 0,
        "`{label}` lost its secret IR instructions during optimization"
    );
    assert!(
        secret_switches <= 1,
        "`{label}` had {secret_switches} secret-dependent branches (expected at most 1 for the final `reveal(is_zero(diff))`)"
    );
}

/// `verify` compares signatures strictly through `Secret` operations with no
/// secret-dependent branches or memory addresses in scalar IR, and produces
/// identical branch counts with zero indirect jumps across keys on x86-64 and
/// arm64.
fn jwt_verify_compares_signature_in_constant_time() {
    let header = r#"{"alg":"HS256"}"#;
    let payload = r#"{"sub":"ct","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600}"#;

    let mut branch_counts_per_target: Option<Vec<(Target, usize)>> = None;
    for (variant, key_bytes) in [
        ("key_a", b"aaaaaaaaaaaaaaaaaaaaaaaaaaaaaaaa" as &[u8]),
        ("key_b", b"zzzzzzzzzzzzzzzzzzzzzzzzzzzzzzzz" as &[u8]),
    ] {
        let token = sign_token(header, payload, key_bytes);
        let key_str = std::str::from_utf8(key_bytes).unwrap();
        let source = format!(
            r#"use std.console (Console)
use std.jwt (Key, verify)
use std.secret (secret)
use std.time (Instant, Time, instant)

struct Code {{ v: Byte }}
impl Exit[Code] {{
  fn exit(value: Code) -> u8 <Console, Alloc> {{ value.v }}
}}

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn main() -> Code <Alloc> {{
  key = Key.hmac(secret({key_lit}.bytes))
  with fixed_time(instant(1700000000000))
  match verify({tok_lit}, key, issuer: "https://login.example.com", audience: "https://notes.example.com") {{
    .ok(_) {{ Code(v: 0) }}
    .err(_) {{ Code(v: 1) }}
  }}
}}
"#,
            key_lit = smith_string_literal(key_str),
            tok_lit = smith_string_literal(&token),
        );

        let label = format!("std.jwt verify {variant}");
        let program = passes(&lower(source.as_bytes()).unwrap_or_else(|e| {
            panic!("failed to compile `{label}`:\n{e:#?}\n\n{source}")
        }));
        assert_verify_secret_discipline(&label, &program);

        let mut current_counts = Vec::new();
        for &target in Target::ALL {
            let (elf, parts) = target.emit_parts(&program);
            let Some((machine, insns)) = machine_code::instructions(&elf) else {
                continue;
            };
            assert!(matches!(machine, Machine::X86_64 | Machine::Arm64));
            let entry = u64::from_le_bytes(elf[0x18..0x20].try_into().unwrap());
            let headers = u64::from_le_bytes(elf[0x20..0x28].try_into().unwrap()) as usize;
            let seg_offset = u64::from_le_bytes(elf[headers + 8..headers + 16].try_into().unwrap());
            let seg_vaddr = u64::from_le_bytes(elf[headers + 16..headers + 24].try_into().unwrap());
            let code_end = parts
                .iter()
                .map(|p| (p.address + p.size - seg_vaddr + seg_offset) as usize)
                .max()
                .unwrap_or((entry - seg_vaddr + seg_offset) as usize);
            let code_insns: Vec<_> = insns.into_iter().filter(|i| i.at < code_end).collect();
            assert!(!code_insns.is_empty());
            let indirects = code_insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::Indirect))
                .count();
            assert_eq!(indirects, 0, "`{label}` on {target:?} emitted indirect jump");
            let branches = code_insns
                .iter()
                .filter(|i| matches!(i.kind, Kind::Branch(_)))
                .count();
            current_counts.push((target, branches));
        }
        assert!(current_counts.len() >= 2);
        if let Some(ref prev) = branch_counts_per_target {
            assert_eq!(
                &current_counts, prev,
                "`{label}` branch count varied with key bytes"
            );
        } else {
            branch_counts_per_target = Some(current_counts);
        }
    }
}

/// `Claims` cannot be constructed outside `std.jwt`, its private field cannot
/// be read, and its public fields cannot be assigned outside `std.jwt`.
fn jwt_claims_cannot_be_constructed_or_mutated_outside_module() {
    let forge_without_private = r#"use std.jwt (Claims)
use std.time (instant)

fn forge() -> Claims <Alloc> {
  Claims(subject: "admin", scopes: ["all"], expires: instant(9999999999000))
}

fn main() <Alloc> {
  _ = forge()
}
"#;
    let forge_with_private = r#"use std.jwt (Claims)
use std.time (instant)

fn forge() -> Claims <Alloc> {
  Claims(subject: "admin", scopes: ["all"], expires: instant(9999999999000), verified: true)
}

fn main() <Alloc> {
  _ = forge()
}
"#;
    let mutate_subject = r#"use std.jwt (Claims, Key, verify)
use std.secret (secret)
use std.time (Time)

fn tamper(c: mut Claims) {
  c.subject = "admin"
}

fn main() <Time, Alloc> {
  match verify("", Key.hmac(secret("".bytes)), issuer: "a", audience: "b") {
    .ok(mut c) { tamper(mut c) }
    .err(_) { }
  }
}
"#;

    for (label, source) in [
        ("forge without private field", forge_without_private),
        ("forge with private field", forge_with_private),
        ("mutate public field", mutate_subject),
    ] {
        let Err(errors) = check(source.as_bytes()) else {
            panic!("expected `{label}` to be refused, but it compiled:\n{source}");
        };
        assert!(
            !errors.is_empty(),
            "expected at least one error for `{label}`"
        );
    }
}

const P256_N: [u64; 4] = [
    0xf3b9cac2fc632551,
    0xbce6faada7179e84,
    0xffffffffffffffff,
    0xffffffff00000000,
];

// (P256_N + 1) / 2 = 2^(-1) mod n
const P256_INV_2: [u64; 4] = [
    0x79dce5617e3192a9,
    0xde737d56d38bcf42,
    0x7fffffffffffffff,
    0x7fffffff80000000,
];

// x(2 * G) on P-256 (fixed test nonce k = 2)
const P256_K2_R_HEX: &str = "7cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978";

// RFC 6979 A.2.5 P-256 test key pair
const ES256_KEY1_D: &str = "c9afa9d845ba75166b5c215767b1d6934e50c3db36e89b127b8a622b120f6721";
const ES256_KEY1_X: &str = "60fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6";
const ES256_KEY1_Y: &str = "7903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299";

// Generator G (d = 1) P-256 test key pair
const ES256_KEY2_D: &str = "0000000000000000000000000000000000000000000000000000000000000001";
const ES256_KEY2_X: &str = "6b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c296";
const ES256_KEY2_Y: &str = "4fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";

fn be32_to_limbs(bytes: &[u8]) -> [u64; 4] {
    assert_eq!(bytes.len(), 32);
    [
        u64::from_be_bytes(bytes[24..32].try_into().unwrap()),
        u64::from_be_bytes(bytes[16..24].try_into().unwrap()),
        u64::from_be_bytes(bytes[8..16].try_into().unwrap()),
        u64::from_be_bytes(bytes[0..8].try_into().unwrap()),
    ]
}

fn limbs_to_be32(limbs: [u64; 4]) -> [u8; 32] {
    let mut out = [0u8; 32];
    out[0..8].copy_from_slice(&limbs[3].to_be_bytes());
    out[8..16].copy_from_slice(&limbs[2].to_be_bytes());
    out[16..24].copy_from_slice(&limbs[1].to_be_bytes());
    out[24..32].copy_from_slice(&limbs[0].to_be_bytes());
    out
}

fn ge_limbs(a: [u64; 4], b: [u64; 4]) -> bool {
    for i in (0..4).rev() {
        if a[i] != b[i] {
            return a[i] > b[i];
        }
    }
    true
}

fn sub_limbs(a: [u64; 4], b: [u64; 4]) -> [u64; 4] {
    let mut out = [0u64; 4];
    let mut borrow = 0u128;
    for i in 0..4 {
        let av = a[i] as u128;
        let bv = b[i] as u128 + borrow;
        if av >= bv {
            out[i] = (av - bv) as u64;
            borrow = 0;
        } else {
            out[i] = ((1u128 << 64) + av - bv) as u64;
            borrow = 1;
        }
    }
    out
}

fn add_mod_n(a: [u64; 4], b: [u64; 4]) -> [u64; 4] {
    let mut out = [0u64; 4];
    let mut carry = 0u128;
    for i in 0..4 {
        let s = a[i] as u128 + b[i] as u128 + carry;
        out[i] = s as u64;
        carry = s >> 64;
    }
    if carry != 0 || ge_limbs(out, P256_N) {
        sub_limbs(out, P256_N)
    } else {
        out
    }
}

fn mul_mod_n(a: [u64; 4], b: [u64; 4]) -> [u64; 4] {
    let mut acc = [0u64; 4];
    let mut base = a;
    for limb in b {
        for bit in 0..64 {
            if (limb >> bit) & 1 == 1 {
                acc = add_mod_n(acc, base);
            }
            base = add_mod_n(base, base);
        }
    }
    acc
}

fn es256_raw_sig(signing_input: &[u8], d_hex: &str) -> [u8; 64] {
    let r = be32_to_limbs(&unhex(P256_K2_R_HEX));
    let d = be32_to_limbs(&unhex(d_hex));
    let mut z = be32_to_limbs(&unhex(&sha256::hex(signing_input)));
    if ge_limbs(z, P256_N) {
        z = sub_limbs(z, P256_N);
    }
    let s = mul_mod_n(add_mod_n(z, mul_mod_n(r, d)), P256_INV_2);
    let mut sig = [0u8; 64];
    sig[..32].copy_from_slice(&limbs_to_be32(r));
    sig[32..].copy_from_slice(&limbs_to_be32(s));
    sig
}

fn sign_es256_token(header: &str, payload: &str, d_hex: &str) -> String {
    let h = base64url_encode(header.as_bytes());
    let p = base64url_encode(payload.as_bytes());
    let signing_input = format!("{h}.{p}");
    let sig = es256_raw_sig(signing_input.as_bytes(), d_hex);
    format!("{signing_input}.{}", base64url_encode(&sig))
}

fn p256_jwk(x_hex: &str, y_hex: &str, kid: Option<&str>, use_val: Option<&str>) -> String {
    let x = base64url_encode(&unhex(x_hex));
    let y = base64url_encode(&unhex(y_hex));
    let mut parts = vec![
        "\"kty\":\"EC\"".to_string(),
        "\"crv\":\"P-256\"".to_string(),
        format!("\"x\":\"{x}\""),
        format!("\"y\":\"{y}\""),
    ];
    if let Some(u) = use_val {
        parts.push(format!("\"use\":\"{u}\""));
    }
    if let Some(k) = kid {
        parts.push(format!("\"kid\":\"{k}\""));
    }
    format!("{{{}}}", parts.join(","))
}

/// Valid ES256 tokens signed with test P-256 keys verify under a custom `Time`
/// handler to their exact `subject`, `scopes`, and `expires`, both with a
/// single JWK and with a JWK Set selected by `kid`.
fn jwt_es256_valid_token_verifies_under_custom_time_handler() {
    let jwk1 = p256_jwk(ES256_KEY1_X, ES256_KEY1_Y, Some("key-1"), Some("sig"));
    let jwk2 = p256_jwk(ES256_KEY2_X, ES256_KEY2_Y, Some("key-2"), None);
    let rsa_sibling = r#"{"kty":"RSA","kid":"rsa-0","n":"AQAB","e":"AQAB"}"#;
    let jwks = format!(r#"{{"keys":[{rsa_sibling},{jwk1},{jwk2}]}}"#);

    let tok_single = sign_es256_token(
        r#"{"alg":"ES256","typ":"JWT","kid":"key-1"}"#,
        r#"{"sub":"ec-user-1","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000000,"scope":"notes:read notes:write"}"#,
        ES256_KEY1_D,
    );
    let tok_jwks = sign_es256_token(
        r#"{"alg":"ES256","kid":"key-2"}"#,
        r#"{"sub":"ec-user-2","iss":"https://login.example.com","aud":["https://other.example.com","https://notes.example.com"],"exp":1700007200}"#,
        ES256_KEY2_D,
    );

    let source = format!(
        r#"use std.console (Console, print)
use std.jwt (Claims, JwtError, Key, verify)
use std.time (Instant, Time, instant, since_1970)

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn show(res: Result[Claims, JwtError]) <Console, Alloc> {{
  match res {{
    .ok(c) {{
      print("ok:{{c.subject}}:{{c.scopes.size}}:{{since_1970(c.expires)}}")
      loop s in c.scopes {{
        print("scope:{{s}}")
      }}
    }}
    .err(e) {{
      print("err:{{e}}")
    }}
  }}
}}

fn main() <Console, Alloc> {{
  with fixed_time(instant(1700000000000))
  show(verify({tok_single}, Key.jwk({jwk1}), issuer: "https://login.example.com", audience: "https://notes.example.com"))
  show(verify({tok_jwks}, Key.jwk({jwks}), issuer: "https://login.example.com", audience: "https://notes.example.com"))
}}
"#,
        tok_single = smith_string_literal(&tok_single),
        jwk1 = smith_string_literal(&jwk1),
        tok_jwks = smith_string_literal(&tok_jwks),
        jwks = smith_string_literal(&jwks),
    );

    assert_eq!(
        run_output(&source),
        "ok:ec-user-1:2:1700003600000\n\
         scope:notes:read\n\
         scope:notes:write\n\
         ok:ec-user-2:0:1700007200000\n"
    );
}

/// Every single-change tampering on an ES256 token, algorithm confusion in
/// either direction, unknown `kid`, invalid JWK (`kty`, `crv`, `use`, `alg`,
/// off-curve point), or bad claims returns the exact `JwtError` and no claims.
fn jwt_es256_tampering_and_bad_jwk_give_exact_error_and_no_claims() {
    let valid_jwk = p256_jwk(ES256_KEY1_X, ES256_KEY1_Y, Some("key-1"), Some("sig"));
    let jwk_no_kid = p256_jwk(ES256_KEY1_X, ES256_KEY1_Y, None, Some("sig"));
    let jwks = format!(r#"{{"keys":[{valid_jwk}]}}"#);

    let valid_header = r#"{"alg":"ES256","typ":"JWT","kid":"key-1"}"#;
    let valid_payload = r#"{"sub":"ec-user-1","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000000,"scope":"notes:read"}"#;
    let valid_token = sign_es256_token(valid_header, valid_payload, ES256_KEY1_D);
    let parts: Vec<&str> = valid_token.split('.').collect();

    // 1. Flip one byte in the 64-byte ES256 signature.
    let mut bad_sig = es256_raw_sig(format!("{}.{}", parts[0], parts[1]).as_bytes(), ES256_KEY1_D);
    bad_sig[31] ^= 0x01;
    let sig_flip = format!("{}.{}.{}", parts[0], parts[1], base64url_encode(&bad_sig));
    let sig_short = format!(
        "{}.{}.{}",
        parts[0],
        parts[1],
        base64url_encode(&bad_sig[..32])
    );

    // 2. Algorithm confusion: HS256 token signed with the JWK bytes as HMAC
    //    secret, verified with Key.jwk -> .algorithm; and valid ES256 token
    //    verified with Key.hmac(secret(jwk.bytes)) -> .algorithm.
    let hs256_with_jwk_secret = sign_token(
        r#"{"alg":"HS256","typ":"JWT","kid":"key-1"}"#,
        valid_payload,
        valid_jwk.as_bytes(),
    );
    let alg_none = sign_es256_token(r#"{"alg":"none","kid":"key-1"}"#, valid_payload, ES256_KEY1_D);

    // 3. Unknown `kid` against single JWK, keyless JWK, and JWKS.
    let unknown_kid_tok = sign_es256_token(
        r#"{"alg":"ES256","kid":"missing-kid"}"#,
        valid_payload,
        ES256_KEY1_D,
    );

    // 4. Invalid JWKs: wrong kty, wrong crv, use != "sig", wrong alg, off-curve point, bad JSON.
    let rsa_jwk = r#"{"kty":"RSA","kid":"key-1","use":"sig","n":"AQAB","e":"AQAB"}"#.to_string();
    let p384_jwk = format!(
        r#"{{"kty":"EC","crv":"P-384","kid":"key-1","use":"sig","x":"{}","y":"{}"}}"#,
        base64url_encode(&unhex(ES256_KEY1_X)),
        base64url_encode(&unhex(ES256_KEY1_Y)),
    );
    let use_enc_jwk = p256_jwk(ES256_KEY1_X, ES256_KEY1_Y, Some("key-1"), Some("enc"));
    let wrong_alg_jwk = format!(
        r#"{{"kty":"EC","crv":"P-256","kid":"key-1","use":"sig","alg":"RS256","x":"{}","y":"{}"}}"#,
        base64url_encode(&unhex(ES256_KEY1_X)),
        base64url_encode(&unhex(ES256_KEY1_Y)),
    );
    let mut off_curve_y = unhex(ES256_KEY1_Y);
    off_curve_y[31] ^= 0x01;
    let off_curve_jwk = format!(
        r#"{{"kty":"EC","crv":"P-256","kid":"key-1","use":"sig","x":"{}","y":"{}"}}"#,
        base64url_encode(&unhex(ES256_KEY1_X)),
        base64url_encode(&off_curve_y),
    );
    let malformed_jwk = "{not valid json".to_string();

    // 5. Claims failures on validly signed ES256 tokens.
    let wrong_iss = sign_es256_token(
        valid_header,
        r#"{"sub":"ec-user-1","iss":"https://evil.example.com","aud":"https://notes.example.com","exp":1700003600}"#,
        ES256_KEY1_D,
    );
    let wrong_aud = sign_es256_token(
        valid_header,
        r#"{"sub":"ec-user-1","iss":"https://login.example.com","aud":"https://other.example.com","exp":1700003600}"#,
        ES256_KEY1_D,
    );
    let expired = sign_es256_token(
        valid_header,
        r#"{"sub":"ec-user-1","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1699999999}"#,
        ES256_KEY1_D,
    );
    let early = sign_es256_token(
        valid_header,
        r#"{"sub":"ec-user-1","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"nbf":1700000001}"#,
        ES256_KEY1_D,
    );

    // Fast cases that fail before P-256 scalar multiplication.
    let fast_cases: Vec<(&str, &str, String, &str)> = vec![
        (
            "alg_hs256_with_jwk",
            &hs256_with_jwk_secret,
            format!("Key.jwk({})", smith_string_literal(&valid_jwk)),
            "algorithm",
        ),
        (
            "alg_es256_with_hmac",
            &valid_token,
            format!("Key.hmac(secret({}.bytes))", smith_string_literal(&valid_jwk)),
            "algorithm",
        ),
        (
            "alg_none_with_jwk",
            &alg_none,
            format!("Key.jwk({})", smith_string_literal(&valid_jwk)),
            "algorithm",
        ),
        (
            "kid_missing_single",
            &unknown_kid_tok,
            format!("Key.jwk({})", smith_string_literal(&valid_jwk)),
            "key",
        ),
        (
            "kid_missing_keyless",
            &unknown_kid_tok,
            format!("Key.jwk({})", smith_string_literal(&jwk_no_kid)),
            "key",
        ),
        (
            "kid_missing_jwks",
            &unknown_kid_tok,
            format!("Key.jwk({})", smith_string_literal(&jwks)),
            "key",
        ),
        (
            "jwk_kty_rsa",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&rsa_jwk)),
            "key",
        ),
        (
            "jwk_crv_p384",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&p384_jwk)),
            "key",
        ),
        (
            "jwk_use_enc",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&use_enc_jwk)),
            "key",
        ),
        (
            "jwk_alg_rs256",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&wrong_alg_jwk)),
            "key",
        ),
        (
            "jwk_off_curve",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&off_curve_jwk)),
            "key",
        ),
        (
            "jwk_malformed",
            &valid_token,
            format!("Key.jwk({})", smith_string_literal(&malformed_jwk)),
            "key",
        ),
        (
            "sig_short",
            &sig_short,
            format!("Key.jwk({})", smith_string_literal(&valid_jwk)),
            "signature",
        ),
    ];

    let run_batch = |batch: &[(&str, &str, String, &str)]| {
        let mut checks = String::new();
        let mut expected = String::new();
        for (name, tok, key_expr, err_name) in batch {
            checks += &format!(
                "  report({name}, verify({tok}, {key_expr}, issuer: \"https://login.example.com\", audience: \"https://notes.example.com\"))\n",
                name = smith_string_literal(name),
                tok = smith_string_literal(tok),
            );
            expected += &format!("{name}:{err_name}\n");
        }
        let source = format!(
            r#"use std.console (Console, print)
use std.jwt (Claims, JwtError, Key, verify)
use std.secret (secret)
use std.time (Instant, Time, instant)

fn fixed_time[T](at: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at }}, sleep: {{ span -> }}, body: body)
}}

fn tag(e: JwtError) -> str {{
  match e {{
    .malformed {{ "malformed" }}
    .key {{ "key" }}
    .algorithm {{ "algorithm" }}
    .signature {{ "signature" }}
    .expired {{ "expired" }}
    .early {{ "early" }}
    .issuer {{ "issuer" }}
    .audience {{ "audience" }}
  }}
}}

fn report(name: str, res: Result[Claims, JwtError]) <Console, Alloc> {{
  match res {{
    .ok(_) {{ print("{{name}}:ok") }}
    .err(e) {{ print("{{name}}:{{tag(e)}}") }}
  }}
}}

fn main() <Console, Alloc> {{
  with fixed_time(instant(1700000000000))
{checks}}}
"#
        );
        assert_eq!(run_output(&source), expected);
    };

    run_batch(&fast_cases);

    // Cases that run P-256 signature verification: run in small chunks to stay
    // well within the evaluator's block limit.
    let key_expr = format!("Key.jwk({})", smith_string_literal(&valid_jwk));
    let verify_cases: Vec<(&str, &str, String, &str)> = vec![
        ("sig_flip", &sig_flip, key_expr.clone(), "signature"),
        ("wrong_iss", &wrong_iss, key_expr.clone(), "issuer"),
        ("wrong_aud", &wrong_aud, key_expr.clone(), "audience"),
        ("expired", &expired, key_expr.clone(), "expired"),
        ("early", &early, key_expr, "early"),
    ];
    for chunk in verify_cases.chunks(2) {
        run_batch(chunk);
    }
}
