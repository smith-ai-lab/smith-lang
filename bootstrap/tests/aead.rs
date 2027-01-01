//! `std.aead`: HKDF-SHA256 (RFC 5869), ChaCha20-Poly1305 (RFC 8439),
//! XChaCha20-Poly1305 (draft-irtf-cfrg-xchacha), and AES-256-GCM (NIST SP 800-38D).

use smith::lower;
use smith::scalar;

use crate::Test;
use crate::numbers::with_header;
use crate::targets;

pub const ONCE: &[Test] = &[
    (
        "hkdf_sha256_matches_rfc_5869_appendix_a_vectors",
        hkdf_sha256_matches_rfc_5869_appendix_a_vectors,
    ),
    (
        "chacha20_poly1305_matches_rfc_8439_vector",
        chacha20_poly1305_matches_rfc_8439_vector,
    ),
    (
        "xchacha20_poly1305_matches_draft_vector",
        xchacha20_poly1305_matches_draft_vector,
    ),
    (
        "aes256_gcm_matches_nist_sp_800_38d_vectors",
        aes256_gcm_matches_nist_sp_800_38d_vectors,
    ),
    (
        "aead_rejects_tampered_inputs_and_invalid_lengths",
        aead_rejects_tampered_inputs_and_invalid_lengths,
    ),
    (
        "aead_seal_random_and_open_prefixed_round_trip",
        aead_seal_random_and_open_prefixed_round_trip,
    ),
];

pub const MACHINE: &[Test] = &[(
    "aead_every_executable_matches_vectors_and_round_trips",
    aead_every_executable_matches_vectors_and_round_trips,
)];

fn from_hex(s: &str) -> Vec<u8> {
    assert_eq!(s.len() % 2, 0);
    (0..s.len())
        .step_by(2)
        .map(|i| u8::from_str_radix(&s[i..i + 2], 16).unwrap())
        .collect()
}

fn list_literal(bytes: &[u8]) -> String {
    if bytes.is_empty() {
        "[]".to_string()
    } else {
        let items: Vec<String> = bytes.iter().map(u8::to_string).collect();
        format!("[{}]", items.join(", "))
    }
}

fn hex_of_lines(lines: &[String]) -> Vec<String> {
    lines.to_vec()
}

fn run_aead(imports: &str, body: &str) -> Vec<String> {
    let source = with_header(format!(
        "use std.aead ({imports})\n\nfn hex_digit(n: Byte) -> str {{\n  digits: Slice[str] = [\"0\", \"1\", \"2\", \"3\", \"4\", \"5\", \"6\", \"7\", \"8\", \"9\", \"a\", \"b\", \"c\", \"d\", \"e\", \"f\"]\n  idx: Nat = n\n  if idx < 16 {{ digits[idx] }} else {{ \"?\" }}\n}}\n\nfn print_hex(xs: List[u8]) <Console, Alloc> {{\n  mut s = \"\"\n  loop b in xs {{\n    hi: Byte = b / 16\n    lo: Byte = b % 16\n    s = \"{{s}}{{hex_digit(hi)}}{{hex_digit(lo)}}\"\n  }}\n  print(s)\n}}\n\nfn main() <Console, Alloc> {{\n{body}}}\n"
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

fn hkdf_sha256_matches_rfc_5869_appendix_a_vectors() {
    // RFC 5869 Appendix A.1 (Test Case 1)
    let ikm1 = from_hex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b");
    let salt1 = from_hex("000102030405060708090a0b0c");
    let info1 = from_hex("f0f1f2f3f4f5f6f7f8f9");
    let prk1 = "077709362c2e32df0ddc3f0dc47bba6390b6c73bb50f9c3122ec844ad7c2b3e5";
    let okm1 = "3cb25f25faacd57a90434f64d0362f2a2d2d0a90cf1a5a4c5db02d56ecc4c5bf34007208d5b887185865";

    // RFC 5869 Appendix A.2 (Test Case 2)
    let ikm2: Vec<u8> = (0x00u8..=0x4f).collect();
    let salt2: Vec<u8> = (0x60u8..=0xaf).collect();
    let info2: Vec<u8> = (0xb0u8..=0xff).collect();
    let prk2 = "06a6b88c5853361a06104c9ceb35b45cef760014904671014a193f40c15fc244";
    let okm2 = "b11e398dc80327a1c8e7f78c596a49344f012eda2d4efad8a050cc4c19afa97c59045a99cac7827271cb41c65e590e09da3275600c2f09b8367793a9aca3db71cc30c58179ec3e87c14c01d5c1f3434f1d87";

    // RFC 5869 Appendix A.3 (Test Case 3: zero-length salt and info)
    let ikm3 = from_hex("0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b0b");
    let prk3 = "19ef24a32c717b167f33a91d6f648bdf96596776afdb6377ac434c1c293ccb04";
    let okm3 = "8da4e775a563c18f715f802a063c5a31b8a11f5c5ee1879ec3454e5f3c738d2d9d201395faa4b61a96c8";

    let body = format!(
        r#"  salt1: List[u8] = {}
  ikm1: List[u8] = {}
  info1: List[u8] = {}
  print_hex(hkdf_extract(salt1, ikm1))
  match hkdf_sha256(salt1, ikm1, info1, 42) {{
    .ok(okm) {{ print_hex(okm) }}
    .err(e) {{ print("err:{{e}}") }}
  }}
  salt2: List[u8] = {}
  ikm2: List[u8] = {}
  info2: List[u8] = {}
  print_hex(hkdf_extract(salt2, ikm2))
  match hkdf_sha256(salt2, ikm2, info2, 82) {{
    .ok(okm) {{ print_hex(okm) }}
    .err(e) {{ print("err:{{e}}") }}
  }}
  empty: List[u8] = []
  ikm3: List[u8] = {}
  print_hex(hkdf_extract(empty, ikm3))
  match hkdf_sha256(empty, ikm3, empty, 42) {{
    .ok(okm) {{ print_hex(okm) }}
    .err(e) {{ print("err:{{e}}") }}
  }}
  match hkdf_expand(hkdf_extract(empty, ikm3), empty, 8161) {{
    .ok(okm) {{ print("unexpected_ok") }}
    .err(e) {{ print("too_long") }}
  }}
  short_prk: List[u8] = [1, 2, 3]
  match hkdf_expand(short_prk, empty, 32) {{
    .ok(okm) {{ print("unexpected_ok") }}
    .err(e) {{ print("short_prk") }}
  }}
"#,
        list_literal(&salt1),
        list_literal(&ikm1),
        list_literal(&info1),
        list_literal(&salt2),
        list_literal(&ikm2),
        list_literal(&info2),
        list_literal(&ikm3),
    );
    let got = hex_of_lines(&run_aead("hkdf_extract, hkdf_expand, hkdf_sha256", &body));
    assert_eq!(
        got,
        vec![prk1, okm1, prk2, okm2, prk3, okm3, "too_long", "short_prk"]
    );
}

fn chacha20_poly1305_matches_rfc_8439_vector() {
    let key = from_hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce = from_hex("070000004041424344454647");
    let aad = from_hex("50515253c0c1c2c3c4c5c6c7");
    let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let expected_ct_tag = concat!(
        "d31a8d34648e60db7b86afbc53ef7ec2a4aded51296e08fea9e2b5a736ee62d6",
        "3dbea45e8ca9671282fafb69da92728b1a71de0a9e060b2905d6a5b67ecd3b36",
        "92ddbd7f2d778b8c9803aee328091b58fab324e4fad675945585808b4831d7bc",
        "3ff4def08e4b7a9de576d26586cec64b6116",
        "1ae10b594f09e26a7e902ecbd0600691",
    );

    let body = format!(
        r#"  key: List[u8] = {}
  nonce: List[u8] = {}
  aad: List[u8] = {}
  pt: List[u8] = {}
  match chacha20_poly1305_seal(key, nonce, aad, pt) {{
    .ok(ct) {{
      print_hex(ct)
      match chacha20_poly1305_open(key, nonce, aad, ct) {{
        .ok(opened) {{ if ct_eq(opened, pt) {{ print("roundtrip_ok") }} else {{ print("mismatch") }} }}
        .err(e) {{ print("open_err:{{e}}") }}
      }}
    }}
    .err(e) {{ print("seal_err:{{e}}") }}
  }}
"#,
        list_literal(&key),
        list_literal(&nonce),
        list_literal(&aad),
        list_literal(pt),
    );
    let got = run_aead(
        "chacha20_poly1305_seal, chacha20_poly1305_open, ct_eq",
        &body,
    );
    assert_eq!(got, vec![expected_ct_tag, "roundtrip_ok"]);
}

fn xchacha20_poly1305_matches_draft_vector() {
    let key = from_hex("808182838485868788898a8b8c8d8e8f909192939495969798999a9b9c9d9e9f");
    let nonce = from_hex("404142434445464748494a4b4c4d4e4f5051525354555657");
    let aad = from_hex("50515253c0c1c2c3c4c5c6c7");
    let pt = b"Ladies and Gentlemen of the class of '99: If I could offer you only one tip for the future, sunscreen would be it.";
    let expected_ct_tag = concat!(
        "bd6d179d3e83d43b9576579493c0e939572a1700252bfaccbed2902c21396cbb",
        "731c7f1b0b4aa6440bf3a82f4eda7e39ae64c6708c54c216cb96b72e1213b452",
        "2f8c9ba40db5d945b11b69b982c1bb9e3f3fac2bc369488f76b2383565d3fff9",
        "21f9664c97637da9768812f615c68b13b52e",
        "c0875924c1c7987947deafd8780acf49",
    );

    let body = format!(
        r#"  key: List[u8] = {}
  nonce: List[u8] = {}
  aad: List[u8] = {}
  pt: List[u8] = {}
  match xchacha20_poly1305_seal(key, nonce, aad, pt) {{
    .ok(ct) {{
      print_hex(ct)
      match xchacha20_poly1305_open(key, nonce, aad, ct) {{
        .ok(opened) {{ if ct_eq(opened, pt) {{ print("roundtrip_ok") }} else {{ print("mismatch") }} }}
        .err(e) {{ print("open_err:{{e}}") }}
      }}
    }}
    .err(e) {{ print("seal_err:{{e}}") }}
  }}
"#,
        list_literal(&key),
        list_literal(&nonce),
        list_literal(&aad),
        list_literal(pt),
    );
    let got = run_aead(
        "xchacha20_poly1305_seal, xchacha20_poly1305_open, ct_eq",
        &body,
    );
    assert_eq!(got, vec![expected_ct_tag, "roundtrip_ok"]);
}

fn aes256_gcm_matches_nist_sp_800_38d_vectors() {
    let vectors: &[(&str, &str, &str, &str, &str)] = &[
        // NIST SP 800-38D Test Case 13: empty plaintext & empty AAD
        (
            "0000000000000000000000000000000000000000000000000000000000000000",
            "000000000000000000000000",
            "",
            "",
            "530f8afbc74536b9a963b4f1c4cb738b",
        ),
        // NIST SP 800-38D Test Case 14: 16-byte plaintext, empty AAD
        (
            "0000000000000000000000000000000000000000000000000000000000000000",
            "000000000000000000000000",
            "",
            "00000000000000000000000000000000",
            "cea7403d4d606b6e074ec5d3baf39d18d0d1c8a799996bf0265b98b5d48ab919",
        ),
        // NIST SP 800-38D Test Case 15: 64-byte multi-block plaintext, empty AAD
        (
            "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
            "cafebabefacedbaddecaf888",
            "",
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b391aafd255",
            "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f662898015adb094dac5d93471bdec1a502270e3cc6c",
        ),
        // NIST SP 800-38D Test Case 16: 60-byte plaintext + 20-byte AAD (partial blocks)
        (
            "feffe9928665731c6d6a8f9467308308feffe9928665731c6d6a8f9467308308",
            "cafebabefacedbaddecaf888",
            "feedfacedeadbeeffeedfacedeadbeefabaddad2",
            "d9313225f88406e5a55909c5aff5269a86a7a9531534f7da2e4c303d8a318a721c3c0c95956809532fcf0e2449a6b525b16aedf5aa0de657ba637b39",
            "522dc1f099567d07f47f37a32a84427d643a8cdcbfe5c0c97598a2bd2555d1aa8cb08e48590dbb3da7b08b1056828838c5f61e6393ba7a0abcc9f66276fc6ece0f4e1768cddf8853bb2d551b",
        ),
    ];

    let mut body = String::new();
    let mut expected = Vec::new();
    for (i, (k, iv, aad, pt, exp)) in vectors.iter().enumerate() {
        body += &format!(
            r#"  k{i}: List[u8] = {}
  iv{i}: List[u8] = {}
  aad{i}: List[u8] = {}
  pt{i}: List[u8] = {}
  match aes256_gcm_seal(k{i}, iv{i}, aad{i}, pt{i}) {{
    .ok(ct) {{
      print_hex(ct)
      match aes256_gcm_open(k{i}, iv{i}, aad{i}, ct) {{
        .ok(opened) {{ if ct_eq(opened, pt{i}) {{ print("ok") }} else {{ print("mismatch") }} }}
        .err(e) {{ print("open_err:{{e}}") }}
      }}
    }}
    .err(e) {{ print("seal_err:{{e}}") }}
  }}
"#,
            list_literal(&from_hex(k)),
            list_literal(&from_hex(iv)),
            list_literal(&from_hex(aad)),
            list_literal(&from_hex(pt)),
        );
        expected.push((*exp).to_string());
        expected.push("ok".to_string());
    }
    let got = run_aead("aes256_gcm_seal, aes256_gcm_open, ct_eq", &body);
    assert_eq!(got, expected);
}

fn aead_rejects_tampered_inputs_and_invalid_lengths() {
    let source = with_header(
        r#"use std.aead (Error, aes256_gcm_open, aes256_gcm_open_prefixed, aes256_gcm_seal, chacha20_poly1305_open, chacha20_poly1305_seal, xchacha20_poly1305_open, xchacha20_poly1305_open_prefixed, xchacha20_poly1305_seal)
use std.bits (bit_xor)
use std.list (copy)

fn flip_bit(xs: List[u8], at: Nat, mask: Byte) -> List[u8] <Alloc> {
  mut res = copy(xs)
  if at < res.size {
    res[at] = bit_xor(res[at], mask)
  }
  res
}

fn is_err(r: Result[List[u8], Error]) -> bool {
  match r {
    .ok(x) { false }
    .err(e) { true }
  }
}

fn unwrap_or_empty(r: Result[List[u8], Error]) -> List[u8] <Alloc> {
  match r {
    .ok(x) { copy(x) }
    .err(e) { [] }
  }
}

fn main() <Console, Alloc> {
  key: List[u8] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16,
    17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32,
  ]
  bad_key: List[u8] = [1, 2, 3]
  nonce12: List[u8] = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
  nonce24: List[u8] = [
    1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12,
    13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24,
  ]
  aad: List[u8] = [10, 20, 30, 40]
  pt: List[u8] = [65, 66, 67, 68, 69, 70, 71, 72]

  mut ok = true

  // Wrong key / nonce / short ciphertext rejections
  if not is_err(aes256_gcm_seal(bad_key, nonce12, aad, pt)) { ok = false }
  if not is_err(aes256_gcm_seal(key, nonce24, aad, pt)) { ok = false }
  if not is_err(aes256_gcm_open(key, nonce12, aad, [1, 2, 3])) { ok = false }
  if not is_err(aes256_gcm_open_prefixed(key, aad, [1, 2, 3])) { ok = false }

  if not is_err(chacha20_poly1305_seal(bad_key, nonce12, aad, pt)) { ok = false }
  if not is_err(chacha20_poly1305_seal(key, nonce24, aad, pt)) { ok = false }
  if not is_err(chacha20_poly1305_open(key, nonce12, aad, [1, 2, 3])) { ok = false }

  if not is_err(xchacha20_poly1305_seal(bad_key, nonce24, aad, pt)) { ok = false }
  if not is_err(xchacha20_poly1305_seal(key, nonce12, aad, pt)) { ok = false }
  if not is_err(xchacha20_poly1305_open(key, nonce24, aad, [1, 2, 3])) { ok = false }
  if not is_err(xchacha20_poly1305_open_prefixed(key, aad, [1, 2, 3])) { ok = false }

  // AES-256-GCM tamper checks: ciphertext, tag, aad, nonce, key
  gcm_ct = unwrap_or_empty(aes256_gcm_seal(key, nonce12, aad, pt))
  if gcm_ct.size != pt.size + 16 { ok = false }
  if not is_err(aes256_gcm_open(key, nonce12, aad, flip_bit(gcm_ct, 0, 1))) { ok = false }
  if gcm_ct.size > 0 {
    if not is_err(aes256_gcm_open(key, nonce12, aad, flip_bit(gcm_ct, gcm_ct.size - 1, 1))) { ok = false }
  }
  if not is_err(aes256_gcm_open(key, nonce12, flip_bit(aad, 2, 4), gcm_ct)) { ok = false }
  if not is_err(aes256_gcm_open(key, flip_bit(nonce12, 5, 8), aad, gcm_ct)) { ok = false }
  if not is_err(aes256_gcm_open(flip_bit(key, 0, 1), nonce12, aad, gcm_ct)) { ok = false }

  // ChaCha20-Poly1305 tamper checks
  cc_ct = unwrap_or_empty(chacha20_poly1305_seal(key, nonce12, aad, pt))
  if cc_ct.size != pt.size + 16 { ok = false }
  if not is_err(chacha20_poly1305_open(key, nonce12, aad, flip_bit(cc_ct, 0, 1))) { ok = false }
  if cc_ct.size > 0 {
    if not is_err(chacha20_poly1305_open(key, nonce12, aad, flip_bit(cc_ct, cc_ct.size - 1, 1))) { ok = false }
  }
  if not is_err(chacha20_poly1305_open(key, nonce12, flip_bit(aad, 0, 2), cc_ct)) { ok = false }
  if not is_err(chacha20_poly1305_open(key, flip_bit(nonce12, 11, 1), aad, cc_ct)) { ok = false }

  // XChaCha20-Poly1305 tamper checks
  xcc_ct = unwrap_or_empty(xchacha20_poly1305_seal(key, nonce24, aad, pt))
  if xcc_ct.size != pt.size + 16 { ok = false }
  if not is_err(xchacha20_poly1305_open(key, nonce24, aad, flip_bit(xcc_ct, 0, 1))) { ok = false }
  if xcc_ct.size > 0 {
    if not is_err(xchacha20_poly1305_open(key, nonce24, aad, flip_bit(xcc_ct, xcc_ct.size - 1, 1))) { ok = false }
  }
  if not is_err(xchacha20_poly1305_open(key, nonce24, flip_bit(aad, 1, 16), xcc_ct)) { ok = false }
  if not is_err(xchacha20_poly1305_open(key, flip_bit(nonce24, 23, 128), aad, xcc_ct)) { ok = false }

  if ok { print("all_rejected") } else { print("fail") }
}
"#.to_string(),
    );
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "all_rejected");
}

fn aead_seal_random_and_open_prefixed_round_trip() {
    let source = with_header(
        r#"use std.aead (aes256_gcm_open_prefixed, aes256_gcm_seal_random, ct_eq, xchacha20_poly1305_open_prefixed, xchacha20_poly1305_seal_random)
use std.entropy (Entropy)

fn main() <Console, Entropy, Alloc> {
  key: List[u8] = [
    10, 20, 30, 40, 50, 60, 70, 80, 90, 100, 110, 120, 130, 140, 150, 160,
    170, 180, 190, 200, 210, 220, 230, 240, 1, 2, 3, 4, 5, 6, 7, 8,
  ]
  aad: List[u8] = [1, 3, 5, 7]
  pt: List[u8] = [72, 101, 108, 108, 111, 44, 32, 83, 109, 105, 116, 104, 33]

  x_blob = match xchacha20_poly1305_seal_random(key, aad, pt) {
    .ok(b) { b }
    .err(e) { [] }
  }
  x_ok = if x_blob.size == 24 + pt.size + 16 {
    match xchacha20_poly1305_open_prefixed(key, aad, x_blob) {
      .ok(opened) { ct_eq(opened, pt) }
      .err(e) { false }
    }
  } else {
    false
  }

  g_blob = match aes256_gcm_seal_random(key, aad, pt) {
    .ok(b) { b }
    .err(e) { [] }
  }
  g_ok = if g_blob.size == 12 + pt.size + 16 {
    match aes256_gcm_open_prefixed(key, aad, g_blob) {
      .ok(opened) { ct_eq(opened, pt) }
      .err(e) { false }
    }
  } else {
    false
  }

  if x_ok and g_ok { print("random_ok") } else { print("fail") }
}
"#.to_string(),
    );
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    assert_eq!(String::from_utf8(out.stdout).unwrap().trim(), "random_ok");
}

fn aead_every_executable_matches_vectors_and_round_trips() {
    let source = with_header(
        r#"use std.aead (aes256_gcm_open_prefixed, aes256_gcm_seal, aes256_gcm_seal_random, ct_eq, hkdf_sha256, xchacha20_poly1305_open_prefixed, xchacha20_poly1305_seal, xchacha20_poly1305_seal_random)
use std.entropy (Entropy)

fn main() <Console, Entropy, Alloc> {
  // HKDF-SHA256 RFC 5869 Case 1 -> derive a 32-byte key
  salt: List[u8] = [0, 1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12]
  ikm: List[u8] = [
    11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11,
    11, 11, 11, 11, 11, 11, 11, 11, 11, 11, 11,
  ]
  info: List[u8] = [240, 241, 242, 243, 244, 245, 246, 247, 248, 249]
  key = match hkdf_sha256(salt, ikm, info, 32) {
    .ok(k) { k }
    .err(e) { [] }
  }
  aad: List[u8] = [1, 2, 3]
  pt: List[u8] = [83, 109, 105, 116, 104, 32, 65, 69, 65, 68]

  // Round-trip XChaCha20-Poly1305 with random nonce
  x_ok = match xchacha20_poly1305_seal_random(key, aad, pt) {
    .ok(blob) {
      match xchacha20_poly1305_open_prefixed(key, aad, blob) {
        .ok(opened) { ct_eq(opened, pt) }
        .err(e) { false }
      }
    }
    .err(e) { false }
  }

  // Round-trip AES-256-GCM with random nonce
  g_ok = match aes256_gcm_seal_random(key, aad, pt) {
    .ok(blob) {
      match aes256_gcm_open_prefixed(key, aad, blob) {
        .ok(opened) { ct_eq(opened, pt) }
        .err(e) { false }
      }
    }
    .err(e) { false }
  }

  // Verify deterministic AES-256-GCM Test Case 13 tag first & last byte
  z32: List[u8] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  ]
  z12: List[u8] = [0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0]
  empty: List[u8] = []
  vec_ok = match aes256_gcm_seal(z32, z12, empty, empty) {
    .ok(tag) { tag.size == 16 and tag[0] == 0x53 and tag[15] == 0x8b }
    .err(e) { false }
  }

  // Verify deterministic XChaCha20-Poly1305 empty seal produces 16-byte tag
  z24: List[u8] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0,
  ]
  xvec_ok = match xchacha20_poly1305_seal(z32, z24, empty, empty) {
    .ok(tag) { tag.size == 16 }
    .err(e) { false }
  }

  if key.size == 32 and x_ok and g_ok and vec_ok and xvec_ok {
    print("parity_ok")
  } else {
    print("fail")
  }
}
"#.to_string(),
    );
    let expected = scalar::Outcome {
        status: 0,
        stdout: b"parity_ok\n".to_vec(),
    };
    for target in targets::runnable() {
        targets::runs_as(source.as_bytes(), target, &expected);
    }
}
