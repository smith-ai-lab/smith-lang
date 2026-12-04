//! `std.ed25519` verifies Ed25519 signatures (RFC 8032), as
//! `knowledge/library/ed25519.md` says.

use smith::scalar::{self, Op, System};
use smith::{check, lower};

use crate::Test;
use crate::numbers::with_header;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "ed25519_verifies_rfc_8032_section_7_1_vectors",
        ed25519_verifies_rfc_8032_section_7_1_vectors,
    ),
    (
        "ed25519_refuses_invalid_keys_and_s_not_below_l",
        ed25519_refuses_invalid_keys_and_s_not_below_l,
    ),
    (
        "ed25519_rejects_single_bit_flips_in_signature_message_or_key",
        ed25519_rejects_single_bit_flips_in_signature_message_or_key,
    ),
    (
        "ed25519_carries_no_effect_and_never_allocates",
        ed25519_carries_no_effect_and_never_allocates,
    ),
];

pub const MACHINE: &[Test] = &[(
    "ed25519_every_executable_verifies_and_rejects_every_single_bit_flip",
    ed25519_every_executable_verifies_and_rejects_every_single_bit_flip,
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
        "use std.ed25519 (public_key, verify)\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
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

// RFC 8032 Section 7.1 test vectors
const PK1: &str = "d75a980182b10ab7d54bfed3c964073a0ee172f3daa62325af021a68f707511a";
const SIG1: &str = "e5564300c360ac729086e2cc806e828a84877f1eb8e5d974d873e065224901555fb8821590a33bacc61e39701cf9b46bd25bf5f0595bbe24655141438e7a100b";

const PK2: &str = "3d4017c3e843895a92b70aa74d1b7ebc9c982ccf2ec4968cc0cd55f12af4660c";
const MSG2: &str = "72";
const SIG2: &str = "92a009a9f0d4cab8720e820b5f642540a2b27b5416503f8fb3762223ebdb69da085ac1e43e15996e458f3613d0f11d8c387b2eaeb4302aeeb00d291612bb0c00";

const PK3: &str = "fc51cd8e6218a1a38da47ed00230f0580816ed13ba3303ac5deb911548908025";
const MSG3: &str = "af82";
const SIG3: &str = "6291d657deec24024827e69c3abe01a30ce548a284743a445e3680d7db5ac3ac18ff9b538d16f290ae67f760984dc6594a7c15e9716ed28dc027beceea1ec40a";

const PK_SHA_ABC: &str = "ec172b93ad5e563bf4932c70e1245034c35467ef2efd4d64ebf819683467e2bf";
const MSG_SHA_ABC: &str = "ddaf35a193617abacc417349ae20413112e6fa4e89a97ea20a9eeee64b55d39a2192992a274fc1a836ba3c23a3feebbd454d4423643ce80e2a9ac94fa54ca49f";
const SIG_SHA_ABC: &str = "dc2a4459e7369633a52b1bf277839a00201009a3efbf3ecb69bea2186c26b58909351fc9ac90b3ecfdfbc7c66431e0303dca179c138ac17ad9bef1177331a704";

/// RFC 8032 section 7.1 test vectors (TEST 1, TEST 2, TEST 3, TEST SHA(abc)).
fn ed25519_verifies_rfc_8032_section_7_1_vectors() {
    let vectors: &[(&str, &str, &str, &str)] = &[
        (PK1, "", SIG1, "RFC 8032 TEST 1 (empty)"),
        (PK2, MSG2, SIG2, "RFC 8032 TEST 2 (0x72)"),
        (PK3, MSG3, SIG3, "RFC 8032 TEST 3 (0xaf82)"),
        (PK_SHA_ABC, MSG_SHA_ABC, SIG_SHA_ABC, "RFC 8032 TEST SHA(abc)"),
    ];

    let mut body = String::new();
    for (i, (pk_hex, msg_hex, sig_hex, _)) in vectors.iter().enumerate() {
        let pk = from_hex(pk_hex);
        let msg = from_hex(msg_hex);
        let sig = from_hex(sig_hex);
        body += &format!(
            "  k{i}: Slice[Byte] = {}\n  m{i}: Slice[Byte] = {}\n  s{i}: Slice[Byte] = {}\n  match public_key(k{i}) {{\n    .ok(pk) {{ if verify(pk, m{i}, s{i}) {{ print(\"true\") }} else {{ print(\"false\") }} }}\n    .err(e) {{ print(\"bad_key\") }}\n  }}\n",
            slice_literal(&pk),
            slice_literal(&msg),
            slice_literal(&sig),
        );
    }
    let got = run_lines(&body);
    assert_eq!(got.len(), vectors.len());
    for ((_, _, _, label), actual) in vectors.iter().zip(&got) {
        assert_eq!(actual, "true", "for {label}");
    }
}

/// Invalid public keys (wrong length, y >= p, off-curve) are refused before any
/// signature is checked; signatures with S >= L or wrong length are refused.
fn ed25519_refuses_invalid_keys_and_s_not_below_l() {
    // y = p = 2^255 - 19 (little-endian: ed ff ... ff 7f)
    let y_eq_p = from_hex("edffffffffffffffffffffffffffffffffffffffffffffffffffffffffffff7f");
    // y = 2 has no square root for x on Ed25519 (off-curve)
    let mut off_curve = vec![0u8; 32];
    off_curve[0] = 2;
    // Negative zero: y = 1, sign = 1 -> x = 0 with sign = 1 is invalid per RFC 8032 §5.1.3
    let mut neg_zero = vec![0u8; 32];
    neg_zero[0] = 1;
    neg_zero[31] = 0x80;

    let bad_keys: Vec<(Vec<u8>, &str)> = vec![
        (vec![], "empty key"),
        (vec![0u8; 31], "31 bytes"),
        (vec![0u8; 33], "33 bytes"),
        (y_eq_p, "y == p"),
        (off_curve, "off-curve y=2"),
        (neg_zero, "negative zero"),
    ];

    let mut body = String::new();
    for (i, (k, _)) in bad_keys.iter().enumerate() {
        body += &format!(
            "  k{i}: Slice[Byte] = {}\n  match public_key(k{i}) {{\n    .ok(pk) {{ print(\"ok\") }}\n    .err(e) {{ print(\"err\") }}\n  }}\n",
            slice_literal(k),
        );
    }

    // Valid key PK1, signature with S = L (not below L) and S = S1 + L (malleable S >= L)
    let pk1 = from_hex(PK1);
    let mut sig_s_eq_l = from_hex(SIG1);
    let l_le = from_hex("edd3f55c1a631258d69cf7a2def9de1400000000000000000000000000000010");
    sig_s_eq_l[32..64].copy_from_slice(&l_le);

    // S1 + L (exact little-endian addition of S1 and L)
    let mut sig_s_plus_l = from_hex(SIG1);
    let mut carry: u16 = 0;
    for j in 0..32 {
        let sum = sig_s_plus_l[32 + j] as u16 + l_le[j] as u16 + carry;
        sig_s_plus_l[32 + j] = (sum & 0xff) as u8;
        carry = sum >> 8;
    }

    let bad_sigs: Vec<(Vec<u8>, &str)> = vec![
        (vec![0u8; 63], "63-byte sig"),
        (vec![0u8; 65], "65-byte sig"),
        (sig_s_eq_l, "S == L"),
        (sig_s_plus_l, "S = S1 + L (>= L)"),
    ];
    body += &format!("  valid_k: Slice[Byte] = {}\n", slice_literal(&pk1));
    body += "  pk = match public_key(valid_k) {\n    .ok(k) { k }\n    .err(e) { return () }\n  }\n";
    for (i, (s, _)) in bad_sigs.iter().enumerate() {
        body += &format!(
            "  s{i}: Slice[Byte] = {}\n  if verify(pk, \"\".bytes, s{i}) {{ print(\"true\") }} else {{ print(\"false\") }}\n",
            slice_literal(s),
        );
    }

    let got = run_lines(&body);
    assert_eq!(got.len(), bad_keys.len() + bad_sigs.len());
    for ((_, label), actual) in bad_keys.iter().zip(&got[..bad_keys.len()]) {
        assert_eq!(actual, "err", "expected err for {label}");
    }
    for ((_, label), actual) in bad_sigs.iter().zip(&got[bad_keys.len()..]) {
        assert_eq!(actual, "false", "expected false for {label}");
    }
}

/// Flipping a single bit in the signature, message, or key causes rejection.
fn ed25519_rejects_single_bit_flips_in_signature_message_or_key() {
    let pk = from_hex(PK3);
    let msg = from_hex(MSG3);
    let sig = from_hex(SIG3);

    let mut cases = Vec::new();
    for &bit in &[0usize, 255, 511] {
        let mut s = sig.clone();
        s[bit / 8] ^= 1 << (bit % 8);
        cases.push((pk.clone(), msg.clone(), s, "sig flip"));
    }
    for &bit in &[0usize, 15] {
        let mut m = msg.clone();
        m[bit / 8] ^= 1 << (bit % 8);
        cases.push((pk.clone(), m, sig.clone(), "msg flip"));
    }
    for &bit in &[0usize, 127, 255] {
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
fn ed25519_carries_no_effect_and_never_allocates() {
    let source = with_header(
        "use std.ed25519 (public_key, verify)\n\nfn pure(k: Slice[Byte], m: Slice[Byte], s: Slice[Byte]) -> bool {\n  match public_key(k) {\n    .ok(pk) { verify(pk, m, s) }\n    .err(e) { false }\n  }\n}\n\nfn main() <Console> {\n  if pure(\"\".bytes, \"\".bytes, \"\".bytes) { print(\"yes\") } else { print(\"no\") }\n}\n".to_string(),
    );
    assert!(check(source.as_bytes()).is_ok(), "for\n{source}");
    let program = lower(source.as_bytes()).unwrap();
    let allocates = program.functions.iter().any(|f| {
        f.blocks
            .iter()
            .flat_map(|b| &b.instructions)
            .any(|i| matches!(i.op, Op::System { call: System::Allocate, .. }))
    });
    assert!(!allocates, "ed25519 should not allocate");
}

/// On every runnable native target, verify RFC 8032 TEST 3 and reject every
/// single bit flip of the 64-byte signature, 2-byte message, and 32-byte key.
fn ed25519_every_executable_verifies_and_rejects_every_single_bit_flip() {
    let pk = from_hex(PK3);
    let msg = from_hex(MSG3);
    let sig = from_hex(SIG3);
    let source = with_header(format!(
        r#"use std.bits (bit_xor, shift_left)
use std.ed25519 (public_key, verify)
use std.list (freeze, push)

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
  msg_bytes: Slice[Byte] = {}
  sig_bytes: Slice[Byte] = {}
  pk = match public_key(pk_bytes) {{
    .ok(k) {{ k }}
    .err(e) {{
      print("bad_key")
      return ()
    }}
  }}
  mut ok = verify(pk, msg_bytes, sig_bytes)
  loop byte in 0..64 {{
    loop bit in 0..8 {{
      mask: Byte = shift_left(1, bit)
      if verify(pk, msg_bytes, flipped(sig_bytes, byte, mask)) {{ ok = false }}
    }}
  }}
  loop byte in 0..2 {{
    loop bit in 0..8 {{
      mask: Byte = shift_left(1, bit)
      if verify(pk, flipped(msg_bytes, byte, mask), sig_bytes) {{ ok = false }}
    }}
  }}
  loop byte in 0..32 {{
    loop bit in 0..8 {{
      mask: Byte = shift_left(1, bit)
      match public_key(flipped(pk_bytes, byte, mask)) {{
        .ok(pk2) {{ if verify(pk2, msg_bytes, sig_bytes) {{ ok = false }} }}
        .err(e) {{ }}
      }}
    }}
  }}
  if ok {{ print("all_ok") }} else {{ print("fail") }}
}}
"#,
        slice_literal(&pk),
        slice_literal(&msg),
        slice_literal(&sig),
    ));
    let expected = scalar::Outcome {
        status: 0,
        stdout: b"all_ok\n".to_vec(),
    };
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
