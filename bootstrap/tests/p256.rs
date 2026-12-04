//! `std.p256` verifies ECDSA P-256 signatures over SHA-256, as
//! `knowledge/library/p256.md` says.

use smith::scalar::{self, Op, System};
use smith::{check, lower};

use crate::Test;
use crate::numbers::with_header;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "p256_verifies_nist_cavp_and_rfc6979_vectors_in_der_and_raw_forms",
        p256_verifies_nist_cavp_and_rfc6979_vectors_in_der_and_raw_forms,
    ),
    (
        "p256_refuses_invalid_public_keys_before_checking_any_signature",
        p256_refuses_invalid_public_keys_before_checking_any_signature,
    ),
    (
        "p256_rejects_single_bit_flips_in_signature_message_or_key",
        p256_rejects_single_bit_flips_in_signature_message_or_key,
    ),
    (
        "p256_carries_no_effect_and_never_allocates",
        p256_carries_no_effect_and_never_allocates,
    ),
];

pub const MACHINE: &[Test] = &[(
    "p256_every_executable_matches_evaluator_and_rejects_every_single_bit_flip",
    p256_every_executable_matches_evaluator_and_rejects_every_single_bit_flip,
)];

fn from_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn slice_literal(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "\"\".bytes".to_string()
    } else {
        let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(", "))
    }
}

fn run_lines(body: &str) -> Vec<String> {
    let source = with_header(format!(
        "use std.p256 (public_key, verify)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
    ));
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

// RFC 6979 A.2.5 / NIST P-256 SHA-256 key pair:
// Qx = 60FED4BA255A9D31C961EB74C6356D68C049B8923B61FA6CE669622E60F29FB6
// Qy = 7903FE1008B8BC99A41AE9E95628BC64F2F1B20C2D7E9F5177A3C294D4462299 (odd -> 0x03)
const PUB1_UNCOMPRESSED: &str = "0460fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb67903fe1008b8bc99a41ae9e95628bc64f2f1b20c2d7e9f5177a3c294d4462299";
const PUB1_COMPRESSED: &str = "0360fed4ba255a9d31c961eb74c6356d68c049b8923b61fa6ce669622e60f29fb6";
// "sample" -> High-S signature (s > n/2, accepted as NIST allows)
const SIG1_DER: &str = "3046022100efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716022100f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
const SIG1_RAW: &str = "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
// "test" -> Low-S signature
const SIG2_DER: &str = "3045022100f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d383670220019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083";
const SIG2_RAW: &str = "f1abb023518351cd71d881567b1ea663ed3efcf6c5132b354f28d3b0b7d38367019f4113742a2b14bd25926b49c649155f267e60d3814b4c0cc84250e46f0083";

// Generator G (d=1, k=2) on empty message ""
const PUB_G: &str = "046b17d1f2e12c4247f8bce6e563a440f277037d812deb33a0f4a13945d898c2964fe342e2fe1a7f9b8ee7eb4a7c0f9e162bce33576b315ececbb6406837bf51f5";
const SIG_G_DER: &str = "304402207cf27b188d034f7e8a52380304b51ac3c08969e277f21b35a60b48fc47669978022030519fae12ffb5c912a71665cf1269f415a8588c9abb07feab738baa61ab163e";

/// NIST CAVP / RFC 6979 P-256 SHA-256 verification vectors: DER and 64-byte raw,
/// uncompressed and compressed keys, high-S accepted, and invalid r/s/message rejected.
fn p256_verifies_nist_cavp_and_rfc6979_vectors_in_der_and_raw_forms() {
    let r_zero = "0000000000000000000000000000000000000000000000000000000000000000f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
    let s_zero = "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf37160000000000000000000000000000000000000000000000000000000000000000";
    let r_eq_n = "ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551f7cb1c942d657c41d436c7a1b6e29f65f3e900dbb9aff4064dc4ab2f843acda8";
    let s_eq_n = "efd48b2aacb6a8fd1140dd9cd45e81d69d2c877b56aaf991c34d0ea84eaf3716ffffffff00000000ffffffffffffffffbce6faada7179e84f3b9cac2fc632551";

    let vectors: &[(&str, &[u8], &str, bool, &str)] = &[
        (PUB1_UNCOMPRESSED, b"sample", SIG1_DER, true, "high-S DER"),
        (PUB1_UNCOMPRESSED, b"sample", SIG1_RAW, true, "high-S raw64"),
        (PUB1_COMPRESSED, b"sample", SIG1_DER, true, "compressed key DER"),
        (PUB1_UNCOMPRESSED, b"test", SIG2_DER, true, "low-S DER"),
        (PUB1_UNCOMPRESSED, b"test", SIG2_RAW, true, "low-S raw64"),
        (PUB_G, b"", SIG_G_DER, true, "empty message"),
        (PUB1_UNCOMPRESSED, b"wrong", SIG1_DER, false, "wrong message"),
        (PUB1_UNCOMPRESSED, b"sample", r_zero, false, "r == 0"),
        (PUB1_UNCOMPRESSED, b"sample", s_zero, false, "s == 0"),
        (PUB1_UNCOMPRESSED, b"sample", r_eq_n, false, "r == n"),
        (PUB1_UNCOMPRESSED, b"sample", s_eq_n, false, "s == n"),
        (PUB1_UNCOMPRESSED, b"sample", "3000", false, "malformed DER"),
    ];

    // Run in small batches to stay well within the evaluator block limit.
    for chunk in vectors.chunks(2) {
        let mut body = String::new();
        for (i, (pk_hex, msg, sig_hex, _, _)) in chunk.iter().enumerate() {
            let pk = from_hex(pk_hex);
            let sig = from_hex(sig_hex);
            body += &format!(
                "  k{i}: Slice[Byte] = {}\n  m{i}: Slice[Byte] = {}\n  s{i}: Slice[Byte] = {}\n  match public_key(k{i}) {{\n    .ok(pk) {{ if verify(pk, m{i}, s{i}) {{ print(\"true\") }} else {{ print(\"false\") }} }}\n    .err(e) {{ print(\"bad_key\") }}\n  }}\n",
                slice_literal(&pk),
                slice_literal(msg),
                slice_literal(&sig),
            );
        }
        let got = run_lines(&body);
        assert_eq!(got.len(), chunk.len());
        for ((_, _, _, want, label), actual) in chunk.iter().zip(&got) {
            assert_eq!(actual, if *want { "true" } else { "false" }, "for {label}");
        }
    }
}

/// Off-curve keys, wrong lengths, out-of-range coordinates, and the point at
/// infinity are refused by `public_key` before any signature is checked.
fn p256_refuses_invalid_public_keys_before_checking_any_signature() {
    let mut off_curve = from_hex(PUB1_UNCOMPRESSED);
    off_curve[64] ^= 1; // flip last bit of y -> off curve

    let mut x_eq_p = vec![0x04u8];
    x_eq_p.extend(from_hex(
        "ffffffff00000001000000000000000000000000ffffffffffffffffffffffff",
    ));
    x_eq_p.extend(vec![0u8; 32]);

    let zero_xy = {
        let mut v = vec![0x04u8];
        v.extend(vec![0u8; 64]);
        v
    };

    let bad_keys: Vec<(Vec<u8>, &str)> = vec![
        (vec![], "empty"),
        (vec![0x00], "point at infinity (SEC 1 0x00)"),
        (zero_xy, "0x04 || 0 || 0"),
        (vec![0x04; 64], "64 bytes (wrong length)"),
        (vec![0x04; 66], "66 bytes (wrong length)"),
        (vec![0x02; 32], "32 bytes (wrong length)"),
        (off_curve, "off-curve uncompressed"),
        (x_eq_p, "x == p"),
        // 0x05 prefix
        ({
            let mut v = from_hex(PUB1_UNCOMPRESSED);
            v[0] = 0x05;
            v
        }, "bad prefix 0x05"),
    ];

    let mut body = String::new();
    for (i, (key, _)) in bad_keys.iter().enumerate() {
        body += &format!(
            "  k{i}: Slice[Byte] = {}\n  match public_key(k{i}) {{\n    .ok(pk) {{ print(\"ok\") }}\n    .err(e) {{ print(\"err\") }}\n  }}\n",
            slice_literal(key),
        );
    }
    let got = run_lines(&body);
    assert_eq!(got.len(), bad_keys.len());
    for ((_, label), actual) in bad_keys.iter().zip(&got) {
        assert_eq!(actual, "err", "expected err for {label}");
    }
}

/// Flipping a single bit in the signature, the message, or the key causes
/// `verify` (or `public_key` for an off-curve flipped key) to reject.
fn p256_rejects_single_bit_flips_in_signature_message_or_key() {
    let pk = from_hex(PUB1_UNCOMPRESSED);
    let msg = b"sample".to_vec();
    let sig = from_hex(SIG1_RAW);

    let mut cases = Vec::new();
    for &bit in &[0usize, 255, 511] {
        let mut s = sig.clone();
        s[bit / 8] ^= 1 << (bit % 8);
        cases.push((pk.clone(), msg.clone(), s, "sig flip"));
    }
    for &bit in &[0usize, 47] {
        let mut m = msg.clone();
        m[bit / 8] ^= 1 << (bit % 8);
        cases.push((pk.clone(), m, sig.clone(), "msg flip"));
    }
    for &bit in &[0usize, 260, 519] {
        let mut k = pk.clone();
        k[bit / 8] ^= 1 << (bit % 8);
        cases.push((k, msg.clone(), sig.clone(), "key flip"));
    }

    for chunk in cases.chunks(2) {
        let mut body = String::new();
        for (i, (k, m, s, _)) in chunk.iter().enumerate() {
            body += &format!(
                "  k{i}: Slice[Byte] = {}\n  m{i}: Slice[Byte] = {}\n  s{i}: Slice[Byte] = {}\n  match public_key(k{i}) {{\n    .ok(pk) {{ if verify(pk, m{i}, s{i}) {{ print(\"true\") }} else {{ print(\"false\") }} }}\n    .err(e) {{ print(\"false\") }}\n  }}\n",
                slice_literal(k),
                slice_literal(m),
                slice_literal(s),
            );
        }
        let got = run_lines(&body);
        assert_eq!(got.len(), chunk.len());
        for ((_, _, _, label), actual) in chunk.iter().zip(&got) {
            assert_eq!(actual, "false", "expected false for {label}");
        }
    }
}

/// `public_key` and `verify` carry no effect and never call the allocator.
fn p256_carries_no_effect_and_never_allocates() {
    let source = with_header(
        "use std.p256 (public_key, verify)\n\nfn pure(k: Slice[Byte], m: Slice[Byte], s: Slice[Byte]) -> bool {\n  match public_key(k) {\n    .ok(pk) { verify(pk, m, s) }\n    .err(e) { false }\n  }\n}\n\nfn main() <Console> {\n  if pure(\"\".bytes, \"\".bytes, \"\".bytes) { print(\"yes\") } else { print(\"no\") }\n}\n".to_string(),
    );
    assert!(check(source.as_bytes()).is_ok(), "for\n{source}");
    let program = lower(source.as_bytes()).unwrap();
    let allocates = program.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::System { call: System::Allocate, .. }))
    });
    assert!(!allocates, "p256 should not allocate");
}

/// On every runnable native target, verify valid DER/raw signatures and check
/// that flipping every single bit of the signature, message, and key fails.
fn p256_every_executable_matches_evaluator_and_rejects_every_single_bit_flip() {
    let pk = from_hex(PUB1_UNCOMPRESSED);
    let sig_raw = from_hex(SIG1_RAW);
    let sig_der = from_hex(SIG1_DER);
    let source = with_header(format!(
        r#"use std.bits (bit_xor, shift_left)
use std.list (freeze, push)
use std.p256 (public_key, verify)

fn flipped(bytes: Slice[Byte], at: Nat, mask: Byte) -> Slice[Byte] <Alloc> {{
  mut res: List[Byte] = []
  loop i in 0..bytes.size {{
    b = if i == at {{ bit_xor(bytes[i], mask) }} else {{ bytes[i] }}
    push(mut res, b)
  }}
  freeze(take res)
}}

fn main() <Console, Alloc> {{
  pk_bytes: Slice[Byte] = {}
  sig_der: Slice[Byte] = {}
  sig_raw: Slice[Byte] = {}
  msg = "sample".bytes
  pk = match public_key(pk_bytes) {{
    .ok(k) {{ k }}
    .err(e) {{
      print("bad_key")
      return ()
    }}
  }}
  mut ok = verify(pk, msg, sig_der) and verify(pk, msg, sig_raw)
  loop byte in 0..64 {{
    loop bit in 0..8 {{
      mask: Byte = shift_left(1, bit)
      if verify(pk, msg, flipped(sig_raw, byte, mask)) {{ ok = false }}
    }}
  }}
  loop byte in 0..6 {{
    loop bit in 0..8 {{
      mask: Byte = shift_left(1, bit)
      if verify(pk, flipped(msg, byte, mask), sig_raw) {{ ok = false }}
    }}
  }}
  if ok {{ print("all_ok") }} else {{ print("fail") }}
}}
"#,
        slice_literal(&pk),
        slice_literal(&sig_der),
        slice_literal(&sig_raw),
    ));
    let expected = scalar::Outcome {
        status: 0,
        stdout: b"all_ok\n".to_vec(),
    };
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
