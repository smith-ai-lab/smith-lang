//! `std.passkey` creates single-use challenges from `Entropy` and verifies
//! WebAuthn Level 3 registration and sign-in ceremonies for ES256 and EdDSA,
//! as `knowledge/library/passkey.md` says.

use smith::{check, lower, scalar};

use crate::Test;
use crate::numbers::with_header;

pub const ONCE: &[Test] = &[
    (
        "passkey_accepts_recorded_es256_and_eddsa_registration_and_sign_in",
        passkey_accepts_recorded_es256_and_eddsa_registration_and_sign_in,
    ),
    (
        "passkey_refuses_every_single_field_mutation_with_matching_error",
        passkey_refuses_every_single_field_mutation_with_matching_error,
    ),
    (
        "passkey_challenge_uses_entropy_and_is_single_use",
        passkey_challenge_uses_entropy_and_is_single_use,
    ),
    (
        "passkey_enforces_security_review_invariants",
        passkey_enforces_security_review_invariants,
    ),
];

// Synthetic recorded WebAuthn Level 3 ceremonies (made up for tests; no
// person's data). RP ID is "example.com", origin is "https://example.com".
const ES256_REG_CH: &str = "030a11181f262d343b424950575e656c737a81888f969da4abb2b9c0c7ced5dc";
const ES256_REG_CD: &str = r#"{"type":"webauthn.create","challenge":"AwoRGB8mLTQ7QklQV15lbHN6gYiPlp2kq7K5wMfO1dw","origin":"https://example.com","crossOrigin":false}"#;
const ES256_ATT_OBJ: &str = "a363666d74646e6f6e656761747453746d74a06861757468446174615894a379a6f6eeafb9a55e378c118034e2751e682fab9f2d30ab13d2125586ce19475d00000007000000000000000000000000000000000010a1a2a3a4a5a6a7a8b1b2b3b4b5b6b7b8a501020326200121582043ec3091b254ba400772bb6ccfb723ca8484e595600aa1ce694d6b6a0e5c07a022582073fd34d82469680101d5a37d5a4900ce8fcf0754e2a28fbffa9f4e2e1f3a74ac";
const ES256_CRED_ID: &str = "a1a2a3a4a5a6a7a8b1b2b3b4b5b6b7b8";
const ES256_AUTH_CH: &str = "05101b26313c47525d68737e89949faab5c0cbd6e1ecf7020d18232e39444f5a";
const ES256_AUTH_CD: &str = r#"{"type":"webauthn.get","challenge":"BRAbJjE8R1JdaHN-iZSfqrXAy9bh7PcCDRgjLjlET1o","origin":"https://example.com","crossOrigin":false}"#;
const ES256_AUTH_DATA: &str = "a379a6f6eeafb9a55e378c118034e2751e682fab9f2d30ab13d2125586ce19471d00000008";
const ES256_SIG: &str = "30450221009d1aa8c48fd012d5dd9e6342d023638c88cb33b721cf37952deb2f23add1a9bc02202713088e848c999a1877660416ca389589ddacdcce2f14cfab6a7e16c0a13f6c";

const EDDSA_REG_CH: &str = "091623303d4a5764717e8b98a5b2bfccd9e6f3000d1a2734414e5b6875828f9c";
const EDDSA_REG_CD: &str = r#"{"type":"webauthn.create","challenge":"CRYjMD1KV2RxfouYpbK_zNnm8wANGic0QU5baHWCj5w","origin":"https://example.com","crossOrigin":false}"#;
const EDDSA_ATT_OBJ: &str = "a363666d74646e6f6e656761747453746d74a06861757468446174615871a379a6f6eeafb9a55e378c118034e2751e682fab9f2d30ab13d2125586ce19474900000000000000000000000000000000000000000010c1c2c3c4c5c6c7c8d1d2d3d4d5d6d7d8a40101032720062158207776e870b93354f2a0b24c23f2a36cc4e80e223218c1b97926fdd018396a2b9b";
const EDDSA_CRED_ID: &str = "c1c2c3c4c5c6c7c8d1d2d3d4d5d6d7d8";
const EDDSA_AUTH_CH: &str = "0112233445566778899aabbccddeef00112233445566778899aabbccddeeff10";
const EDDSA_AUTH_CD: &str = r#"{"type":"webauthn.get","challenge":"ARIjNEVWZ3iJmqu8zd7vABEiM0RVZneImaq7zN3u_xA","origin":"https://example.com","crossOrigin":false}"#;
const EDDSA_AUTH_DATA: &str = "a379a6f6eeafb9a55e378c118034e2751e682fab9f2d30ab13d2125586ce19470d00000001";
const EDDSA_SIG: &str = "58322e030fb1c4c90c64b12464a67b8d410bf2c7ec625c3218d3006a1a322d1cf7c28aa14e1d15b2d9f52746729b493ba9cdce7ff3d1b14197c26cebb3536206";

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

fn run_passkey_program(body: &str) -> Vec<String> {
    let helper = r#"use std.entropy (Entropy)
use std.list (push)
use std.passkey (PasskeyError, PublicKey, challenge, challenge_bytes, challenge_from_bytes, challenge_text, verify_authentication, verify_registration)

fn err_tag(e: PasskeyError) -> str {
  match e {
    .challenge { "challenge" }
    .origin(_) { "origin" }
    .rp_id_hash { "rp_id_hash" }
    .ceremony_type(_) { "ceremony_type" }
    .user_presence { "user_presence" }
    .user_verification { "user_verification" }
    .signature { "signature" }
    .algorithm(_) { "algorithm" }
    .attestation(_) { "attestation" }
    .malformed(_) { "malformed" }
  }
}

fn main() <Console, Alloc> {
"#;
    let source = with_header(format!("{helper}{body}}}\n"));
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out = scalar::run(&program);
    assert_eq!(out.status, 0, "for\n{source}");
    String::from_utf8(out.stdout)
        .unwrap()
        .lines()
        .map(str::to_string)
        .collect()
}

fn passkey_accepts_recorded_es256_and_eddsa_registration_and_sign_in() {
    let body = format!(
        r#"
  es_reg_ch = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(e) {{
      print("bad")
      return
    }}
  }}
  es_reg = match verify_registration(
    take es_reg_ch,
    {es_reg_cd},
    {es_att_obj},
    rp_id: "example.com",
    origin: "https://example.com",
    require_user_verification: true,
  ) {{
    .ok(r) {{ r }}
    .err(e) {{
      print("es_reg_err:{{err_tag(e)}}")
      return
    }}
  }}
  es_kind = match es_reg.public_key {{
    .es256(_) {{ "es256" }}
    .eddsa(_) {{ "eddsa" }}
  }}
  es_id_ok = es_reg.credential_id == {es_cred_id}
  print("es_reg:{{es_kind}}:{{es_id_ok}}:{{es_reg.backed_up}}:{{es_reg.sign_count}}")

  es_auth_ch = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(e) {{
      print("bad")
      return
    }}
  }}
  es_auth = match verify_authentication(
    take es_auth_ch,
    es_reg.public_key,
    {es_auth_cd},
    {es_auth_data},
    {es_sig},
    rp_id: "example.com",
    origin: "https://example.com",
    require_user_verification: true,
  ) {{
    .ok(a) {{ a }}
    .err(e) {{
      print("es_auth_err:{{err_tag(e)}}")
      return
    }}
  }}
  print("es_auth:{{es_auth.backed_up}}:{{es_auth.sign_count}}")

  ed_reg_ch = match challenge_from_bytes({ed_reg_ch}) {{
    .ok(c) {{ c }}
    .err(e) {{
      print("bad")
      return
    }}
  }}
  ed_reg = match verify_registration(
    take ed_reg_ch,
    {ed_reg_cd},
    {ed_att_obj},
    rp_id: "example.com",
    origin: "https://example.com",
  ) {{
    .ok(r) {{ r }}
    .err(e) {{
      print("ed_reg_err:{{err_tag(e)}}")
      return
    }}
  }}
  ed_kind = match ed_reg.public_key {{
    .es256(_) {{ "es256" }}
    .eddsa(_) {{ "eddsa" }}
  }}
  ed_id_ok = ed_reg.credential_id == {ed_cred_id}
  print("ed_reg:{{ed_kind}}:{{ed_id_ok}}:{{ed_reg.backed_up}}:{{ed_reg.sign_count}}")

  ed_auth_ch = match challenge_from_bytes({ed_auth_ch}) {{
    .ok(c) {{ c }}
    .err(e) {{
      print("bad")
      return
    }}
  }}
  ed_auth = match verify_authentication(
    take ed_auth_ch,
    ed_reg.public_key,
    {ed_auth_cd},
    {ed_auth_data},
    {ed_sig},
    rp_id: "example.com",
    origin: "https://example.com",
    require_user_verification: true,
  ) {{
    .ok(a) {{ a }}
    .err(e) {{
      print("ed_auth_err:{{err_tag(e)}}")
      return
    }}
  }}
  print("ed_auth:{{ed_auth.backed_up}}:{{ed_auth.sign_count}}")
"#,
        es_reg_ch = slice_literal(&from_hex(ES256_REG_CH)),
        es_reg_cd = slice_literal(ES256_REG_CD.as_bytes()),
        es_att_obj = slice_literal(&from_hex(ES256_ATT_OBJ)),
        es_cred_id = slice_literal(&from_hex(ES256_CRED_ID)),
        es_auth_ch = slice_literal(&from_hex(ES256_AUTH_CH)),
        es_auth_cd = slice_literal(ES256_AUTH_CD.as_bytes()),
        es_auth_data = slice_literal(&from_hex(ES256_AUTH_DATA)),
        es_sig = slice_literal(&from_hex(ES256_SIG)),
        ed_reg_ch = slice_literal(&from_hex(EDDSA_REG_CH)),
        ed_reg_cd = slice_literal(EDDSA_REG_CD.as_bytes()),
        ed_att_obj = slice_literal(&from_hex(EDDSA_ATT_OBJ)),
        ed_cred_id = slice_literal(&from_hex(EDDSA_CRED_ID)),
        ed_auth_ch = slice_literal(&from_hex(EDDSA_AUTH_CH)),
        ed_auth_cd = slice_literal(EDDSA_AUTH_CD.as_bytes()),
        ed_auth_data = slice_literal(&from_hex(EDDSA_AUTH_DATA)),
        ed_sig = slice_literal(&from_hex(EDDSA_SIG)),
    );
    let lines = run_passkey_program(&body);
    assert_eq!(
        lines,
        vec![
            "es_reg:es256:true:true:7",
            "es_auth:true:8",
            "ed_reg:eddsa:true:false:0",
            "ed_auth:false:1",
        ]
    );
}

fn passkey_refuses_every_single_field_mutation_with_matching_error() {
    let es_att = from_hex(ES256_ATT_OBJ);
    let auth_data_offset = es_att
        .windows(4)
        .position(|w| w == [0xa3, 0x79, 0xa6, 0xf6])
        .unwrap();
    let flags_offset = auth_data_offset + 32;
    assert_eq!(es_att[flags_offset], 0x5d);

    let mut att_bad_rp = es_att.clone();
    att_bad_rp[auth_data_offset] ^= 0x01;

    let mut att_no_up = es_att.clone();
    att_no_up[flags_offset] &= !0x01;

    let mut att_no_uv = es_att.clone();
    att_no_uv[flags_offset] &= !0x04;

    let mut att_bs_no_be = es_att.clone();
    att_bs_no_be[flags_offset] &= !0x08;

    let alg_offset = es_att
        .windows(3)
        .position(|w| w == [0x01, 0x02, 0x03])
        .unwrap()
        + 3;
    assert_eq!(es_att[alg_offset], 0x26);
    let mut att_bad_alg = es_att.clone();
    att_bad_alg[alg_offset] = 0x2f;

    let fmt_offset = es_att.windows(4).position(|w| w == b"none").unwrap();
    let mut att_bad_fmt = es_att.clone();
    att_bad_fmt[fmt_offset..fmt_offset + 4].copy_from_slice(b"pack");

    let es_ad = from_hex(ES256_AUTH_DATA);
    let mut es_ad_bad_rp = es_ad.clone();
    es_ad_bad_rp[0] ^= 0x01;
    let mut es_ad_no_up = es_ad.clone();
    es_ad_no_up[32] &= !0x01;
    let mut es_ad_no_uv = es_ad.clone();
    es_ad_no_uv[32] &= !0x04;
    let mut es_ad_bad_count = es_ad.clone();
    es_ad_bad_count[36] ^= 0x01;

    let mut es_bad_sig = from_hex(ES256_SIG);
    let last_es = es_bad_sig.len() - 1;
    es_bad_sig[last_es] ^= 0x01;

    let mut ed_bad_sig = from_hex(EDDSA_SIG);
    ed_bad_sig[0] ^= 0x01;

    let mut wrong_ch = from_hex(ES256_REG_CH);
    wrong_ch[0] ^= 0xff;
    let mut wrong_auth_ch = from_hex(ES256_AUTH_CH);
    wrong_auth_ch[0] ^= 0xff;

    let reg_cd_wrong_type = ES256_REG_CD.replace("webauthn.create", "webauthn.get");
    let auth_cd_wrong_type = ES256_AUTH_CD.replace("webauthn.get", "webauthn.create");

    let body = format!(
        r#"
  es_ch0 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  es_pk = match verify_registration(take es_ch0, {es_reg_cd}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(r) {{ r.public_key }}
    .err(_) {{ return }}
  }}
  ed_ch0 = match challenge_from_bytes({ed_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  ed_pk = match verify_registration(take ed_ch0, {ed_reg_cd}, {ed_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(r) {{ r.public_key }}
    .err(_) {{ return }}
  }}

  c1 = match challenge_from_bytes({wrong_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c1, {es_reg_cd}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_ch") }}
    .err(e) {{ print("reg_ch:{{err_tag(e)}}") }}
  }}

  c2 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c2, {es_reg_cd}, {es_att_obj}, rp_id: "example.com", origin: "https://evil.example") {{
    .ok(_) {{ print("FAIL:reg_origin") }}
    .err(e) {{ print("reg_origin:{{err_tag(e)}}") }}
  }}

  c3 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c3, {es_reg_cd}, {att_bad_rp}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_rp") }}
    .err(e) {{ print("reg_rp:{{err_tag(e)}}") }}
  }}

  c4 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c4, {reg_cd_wrong_type}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_type") }}
    .err(e) {{ print("reg_type:{{err_tag(e)}}") }}
  }}

  c5 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c5, {es_reg_cd}, {att_no_up}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_up") }}
    .err(e) {{ print("reg_up:{{err_tag(e)}}") }}
  }}

  c6 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c6, {es_reg_cd}, {att_no_uv}, rp_id: "example.com", origin: "https://example.com", require_user_verification: true) {{
    .ok(_) {{ print("FAIL:reg_uv") }}
    .err(e) {{ print("reg_uv:{{err_tag(e)}}") }}
  }}

  c7 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c7, {es_reg_cd}, {att_bad_alg}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_alg") }}
    .err(e) {{ print("reg_alg:{{err_tag(e)}}") }}
  }}

  c8 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c8, {es_reg_cd}, {att_bad_fmt}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_att") }}
    .err(e) {{ print("reg_att:{{err_tag(e)}}") }}
  }}

  c9 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c9, {es_reg_cd}, {att_bs_no_be}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_bs_be") }}
    .err(e) {{ print("reg_bs_be:{{err_tag(e)}}") }}
  }}

  a1 = match challenge_from_bytes({wrong_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a1, es_pk, {es_auth_cd}, {es_auth_data}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_ch") }}
    .err(e) {{ print("auth_ch:{{err_tag(e)}}") }}
  }}

  a2 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a2, es_pk, {es_auth_cd}, {es_auth_data}, {es_sig}, rp_id: "example.com", origin: "https://evil.example") {{
    .ok(_) {{ print("FAIL:auth_origin") }}
    .err(e) {{ print("auth_origin:{{err_tag(e)}}") }}
  }}

  a3 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a3, es_pk, {es_auth_cd}, {es_ad_bad_rp}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_rp") }}
    .err(e) {{ print("auth_rp:{{err_tag(e)}}") }}
  }}

  a4 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a4, es_pk, {auth_cd_wrong_type}, {es_auth_data}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_type") }}
    .err(e) {{ print("auth_type:{{err_tag(e)}}") }}
  }}

  a5 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a5, es_pk, {es_auth_cd}, {es_ad_no_up}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_up") }}
    .err(e) {{ print("auth_up:{{err_tag(e)}}") }}
  }}

  a6 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a6, es_pk, {es_auth_cd}, {es_ad_no_uv}, {es_sig}, rp_id: "example.com", origin: "https://example.com", require_user_verification: true) {{
    .ok(_) {{ print("FAIL:auth_uv") }}
    .err(e) {{ print("auth_uv:{{err_tag(e)}}") }}
  }}

  a7 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a7, es_pk, {es_auth_cd}, {es_auth_data}, {es_bad_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_es_sig") }}
    .err(e) {{ print("auth_es_sig:{{err_tag(e)}}") }}
  }}

  a8 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a8, es_pk, {es_auth_cd}, {es_ad_bad_count}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_es_count") }}
    .err(e) {{ print("auth_es_count:{{err_tag(e)}}") }}
  }}

  a9 = match challenge_from_bytes({ed_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a9, ed_pk, {ed_auth_cd}, {ed_auth_data}, {ed_bad_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_ed_sig") }}
    .err(e) {{ print("auth_ed_sig:{{err_tag(e)}}") }}
  }}
"#,
        es_reg_ch = slice_literal(&from_hex(ES256_REG_CH)),
        es_reg_cd = slice_literal(ES256_REG_CD.as_bytes()),
        es_att_obj = slice_literal(&es_att),
        ed_reg_ch = slice_literal(&from_hex(EDDSA_REG_CH)),
        ed_reg_cd = slice_literal(EDDSA_REG_CD.as_bytes()),
        ed_att_obj = slice_literal(&from_hex(EDDSA_ATT_OBJ)),
        wrong_ch = slice_literal(&wrong_ch),
        att_bad_rp = slice_literal(&att_bad_rp),
        reg_cd_wrong_type = slice_literal(reg_cd_wrong_type.as_bytes()),
        att_no_up = slice_literal(&att_no_up),
        att_no_uv = slice_literal(&att_no_uv),
        att_bad_alg = slice_literal(&att_bad_alg),
        att_bad_fmt = slice_literal(&att_bad_fmt),
        att_bs_no_be = slice_literal(&att_bs_no_be),
        wrong_auth_ch = slice_literal(&wrong_auth_ch),
        es_auth_ch = slice_literal(&from_hex(ES256_AUTH_CH)),
        es_auth_cd = slice_literal(ES256_AUTH_CD.as_bytes()),
        es_auth_data = slice_literal(&es_ad),
        es_sig = slice_literal(&from_hex(ES256_SIG)),
        es_ad_bad_rp = slice_literal(&es_ad_bad_rp),
        auth_cd_wrong_type = slice_literal(auth_cd_wrong_type.as_bytes()),
        es_ad_no_up = slice_literal(&es_ad_no_up),
        es_ad_no_uv = slice_literal(&es_ad_no_uv),
        es_bad_sig = slice_literal(&es_bad_sig),
        es_ad_bad_count = slice_literal(&es_ad_bad_count),
        ed_auth_ch = slice_literal(&from_hex(EDDSA_AUTH_CH)),
        ed_auth_cd = slice_literal(EDDSA_AUTH_CD.as_bytes()),
        ed_auth_data = slice_literal(&from_hex(EDDSA_AUTH_DATA)),
        ed_bad_sig = slice_literal(&ed_bad_sig),
    );
    let lines = run_passkey_program(&body);
    assert_eq!(
        lines,
        vec![
            "reg_ch:challenge",
            "reg_origin:origin",
            "reg_rp:rp_id_hash",
            "reg_type:ceremony_type",
            "reg_up:user_presence",
            "reg_uv:user_verification",
            "reg_alg:algorithm",
            "reg_att:attestation",
            "reg_bs_be:malformed",
            "auth_ch:challenge",
            "auth_origin:origin",
            "auth_rp:rp_id_hash",
            "auth_type:ceremony_type",
            "auth_up:user_presence",
            "auth_uv:user_verification",
            "auth_es_sig:signature",
            "auth_es_count:signature",
            "auth_ed_sig:signature",
        ]
    );
}

fn passkey_challenge_uses_entropy_and_is_single_use() {
    let missing_entropy = r#"use std.passkey (challenge)

fn make() <Alloc> {
  c = challenge()
}

fn main() <Alloc> {
  make()
}
"#;
    let Err(errors) = check(missing_entropy.as_bytes()) else {
        panic!("expected missing Entropy error");
    };
    assert!(
        errors.iter().any(|e| e.message.contains("Entropy")),
        "expected Entropy error, got {errors:?}"
    );

    let reused_challenge = r#"use std.entropy (Entropy)
use std.passkey (challenge, verify_registration)

fn reuse() <Entropy, Alloc> {
  c = challenge()
  r1 = verify_registration(take c, "".bytes, "".bytes, rp_id: "example.com", origin: "https://example.com")
  r2 = verify_registration(take c, "".bytes, "".bytes, rp_id: "example.com", origin: "https://example.com")
}

fn main() <Entropy, Alloc> {
  reuse()
}
"#;
    let Err(errors) = check(reused_challenge.as_bytes()) else {
        panic!("expected reuse of Challenge to be refused");
    };
    assert!(!errors.is_empty());

    let body = format!(
        r#"
  c = Entropy(
    fill: fn(bytes: mut List[Byte]) {{
      fixed: Slice[Byte] = {es_reg_ch}
      mut made: List[Byte] = []
      loop b in fixed {{ push(mut made, b) }}
      bytes = made
    }},
    body: {{ challenge() }},
  )
  text = challenge_text(c)
  raw = challenge_bytes(c)
  print("text:{{text}}")
  print("b0:{{raw[0]}}:b31:{{raw[31]}}")
  match verify_registration(take c, {es_reg_cd}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(r) {{ print("reg_ok:{{r.sign_count}}") }}
    .err(e) {{ print("reg_err:{{err_tag(e)}}") }}
  }}
  match challenge_from_bytes([1, 2, 3]) {{
    .ok(_) {{ print("FAIL:short") }}
    .err(e) {{ print("short:{{err_tag(e)}}") }}
  }}
"#,
        es_reg_ch = slice_literal(&from_hex(ES256_REG_CH)),
        es_reg_cd = slice_literal(ES256_REG_CD.as_bytes()),
        es_att_obj = slice_literal(&from_hex(ES256_ATT_OBJ)),
    );
    let lines = run_passkey_program(&body);
    assert_eq!(
        lines,
        vec![
            "text:AwoRGB8mLTQ7QklQV15lbHN6gYiPlp2kq7K5wMfO1dw",
            "b0:3:b31:220",
            "reg_ok:7",
            "short:malformed",
        ]
    );
}

fn passkey_enforces_security_review_invariants() {
    let es_att = from_hex(ES256_ATT_OBJ);
    let ed_att = from_hex(EDDSA_ATT_OBJ);
    let es_ad = from_hex(ES256_AUTH_DATA);

    // 1. crossOrigin: true (and non-boolean) rejected in both registration and authentication.
    let reg_cd_cross_origin = ES256_REG_CD.replace(r#""crossOrigin":false"#, r#""crossOrigin":true"#);
    let auth_cd_cross_origin =
        ES256_AUTH_CD.replace(r#""crossOrigin":false"#, r#""crossOrigin":true"#);
    let reg_cd_bad_cross_origin =
        ES256_REG_CD.replace(r#""crossOrigin":false"#, r#""crossOrigin":"false""#);

    // 2. AT flag (0x40) rejected in verify_authentication (both 37-byte and with trailing bytes).
    let mut es_ad_at_37 = es_ad.clone();
    es_ad_at_37[32] |= 0x40;
    let mut es_ad_at_trailing = es_ad_at_37.clone();
    es_ad_at_trailing.extend_from_slice(&[0x00, 0x01, 0x02, 0x03]);

    // 3. Valid raw 64-byte (r || s) ES256 signature rejected (ASN.1 DER required).
    let es_sig_raw = from_hex(
        "9d1aa8c48fd012d5dd9e6342d023638c88cb33b721cf37952deb2f23add1a9bc\
         2713088e848c999a1877660416ca389589ddacdcce2f14cfab6a7e16c0a13f6c",
    );
    assert_eq!(es_sig_raw.len(), 64);

    // 4a. Duplicate "fmt" key in attestationObject ("packed" then "none").
    assert_eq!(es_att[0], 0xa3);
    let mut att_dup_fmt = vec![0xa4];
    // "fmt": "packed"
    att_dup_fmt.extend_from_slice(&[0x63, b'f', b'm', b't', 0x66]);
    att_dup_fmt.extend_from_slice(b"packed");
    att_dup_fmt.extend_from_slice(&es_att[1..]);

    // 4b. Duplicate key 3 (alg) in COSE public key map (alg = -16 then alg = -7).
    let auth_len_idx = es_att
        .windows(2)
        .position(|w| w == [0x58, 0x94])
        .unwrap()
        + 1;
    let cose_idx = es_att
        .windows(5)
        .position(|w| w == [0xa5, 0x01, 0x02, 0x03, 0x26])
        .unwrap();
    let mut att_dup_cose_alg = es_att.clone();
    att_dup_cose_alg[auth_len_idx] = 0x96;
    att_dup_cose_alg[cose_idx] = 0xa6;
    att_dup_cose_alg.splice(cose_idx + 3..cose_idx + 3, [0x03, 0x2f]);

    // 4c. Duplicate key -2 (x) in COSE public key map.
    let x_idx = es_att
        .windows(3)
        .position(|w| w == [0x21, 0x58, 0x20])
        .unwrap();
    let mut att_dup_cose_x = es_att.clone();
    att_dup_cose_x[auth_len_idx] = 0x94 + 35;
    att_dup_cose_x[cose_idx] = 0xa6;
    let mut dup_x = vec![0x21, 0x58, 0x20];
    dup_x.extend_from_slice(&[0u8; 32]);
    att_dup_cose_x.splice(x_idx..x_idx, dup_x);

    // 5. Polish: mismatched crv for ES256 returns malformed (not algorithm).
    let crv_idx = es_att
        .windows(3)
        .position(|w| w == [0x26, 0x20, 0x01])
        .unwrap()
        + 2;
    let mut att_bad_crv = es_att.clone();
    att_bad_crv[crv_idx] = 0x02;

    // 6. Polish: unexpected -3 (y) on EdDSA OKP key returns malformed.
    let ed_auth_len_idx = ed_att
        .windows(2)
        .position(|w| w == [0x58, 0x71])
        .unwrap()
        + 1;
    let ed_cose_idx = ed_att
        .windows(5)
        .position(|w| w == [0xa4, 0x01, 0x01, 0x03, 0x27])
        .unwrap();
    let mut ed_att_with_y = ed_att.clone();
    ed_att_with_y[ed_auth_len_idx] = 0x71 + 3;
    ed_att_with_y[ed_cose_idx] = 0xa5;
    // Append -3: h'00' (0x22, 0x41, 0x00) at end of COSE map.
    ed_att_with_y.extend_from_slice(&[0x22, 0x41, 0x00]);

    // 7. Polish: non-empty attStmt for "none" returns malformed (not attestation).
    let att_stmt_idx = es_att
        .windows(8)
        .position(|w| w == [0x67, b'a', b't', b't', b'S', b't', b'm', b't'])
        .unwrap()
        + 8;
    assert_eq!(es_att[att_stmt_idx], 0xa0);
    let mut att_non_empty_stmt = es_att.clone();
    att_non_empty_stmt.splice(att_stmt_idx..att_stmt_idx + 1, [0xa1, 0x61, b'x', 0x01]);

    let body = format!(
        r#"
  es_ch0 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  es_pk = match verify_registration(take es_ch0, {es_reg_cd}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(r) {{ r.public_key }}
    .err(_) {{ return }}
  }}

  c1 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c1, {reg_cd_cross_origin}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_cross_origin") }}
    .err(e) {{ print("reg_cross_origin:{{err_tag(e)}}") }}
  }}

  c2 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c2, {reg_cd_bad_cross_origin}, {es_att_obj}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_bad_cross_origin") }}
    .err(e) {{ print("reg_bad_cross_origin:{{err_tag(e)}}") }}
  }}

  a1 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a1, es_pk, {auth_cd_cross_origin}, {es_auth_data}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_cross_origin") }}
    .err(e) {{ print("auth_cross_origin:{{err_tag(e)}}") }}
  }}

  a2 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a2, es_pk, {es_auth_cd}, {es_ad_at_37}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_at_37") }}
    .err(e) {{ print("auth_at_37:{{err_tag(e)}}") }}
  }}

  a3 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a3, es_pk, {es_auth_cd}, {es_ad_at_trailing}, {es_sig}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_at_trailing") }}
    .err(e) {{ print("auth_at_trailing:{{err_tag(e)}}") }}
  }}

  a4 = match challenge_from_bytes({es_auth_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_authentication(take a4, es_pk, {es_auth_cd}, {es_auth_data}, {es_sig_raw}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:auth_es_raw_sig") }}
    .err(e) {{ print("auth_es_raw_sig:{{err_tag(e)}}") }}
  }}

  c3 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c3, {es_reg_cd}, {att_dup_fmt}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_dup_fmt") }}
    .err(e) {{ print("reg_dup_fmt:{{err_tag(e)}}") }}
  }}

  c4 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c4, {es_reg_cd}, {att_dup_cose_alg}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_dup_cose_alg") }}
    .err(e) {{ print("reg_dup_cose_alg:{{err_tag(e)}}") }}
  }}

  c5 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c5, {es_reg_cd}, {att_dup_cose_x}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_dup_cose_x") }}
    .err(e) {{ print("reg_dup_cose_x:{{err_tag(e)}}") }}
  }}

  c6 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c6, {es_reg_cd}, {att_bad_crv}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_bad_crv") }}
    .err(e) {{ print("reg_bad_crv:{{err_tag(e)}}") }}
  }}

  c7 = match challenge_from_bytes({ed_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c7, {ed_reg_cd}, {ed_att_with_y}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_ed_with_y") }}
    .err(e) {{ print("reg_ed_with_y:{{err_tag(e)}}") }}
  }}

  c8 = match challenge_from_bytes({es_reg_ch}) {{
    .ok(c) {{ c }}
    .err(_) {{ return }}
  }}
  match verify_registration(take c8, {es_reg_cd}, {att_non_empty_stmt}, rp_id: "example.com", origin: "https://example.com") {{
    .ok(_) {{ print("FAIL:reg_non_empty_stmt") }}
    .err(e) {{ print("reg_non_empty_stmt:{{err_tag(e)}}") }}
  }}
"#,
        es_reg_ch = slice_literal(&from_hex(ES256_REG_CH)),
        es_reg_cd = slice_literal(ES256_REG_CD.as_bytes()),
        es_att_obj = slice_literal(&es_att),
        ed_reg_ch = slice_literal(&from_hex(EDDSA_REG_CH)),
        ed_reg_cd = slice_literal(EDDSA_REG_CD.as_bytes()),
        es_auth_ch = slice_literal(&from_hex(ES256_AUTH_CH)),
        es_auth_cd = slice_literal(ES256_AUTH_CD.as_bytes()),
        es_auth_data = slice_literal(&es_ad),
        es_sig = slice_literal(&from_hex(ES256_SIG)),
        reg_cd_cross_origin = slice_literal(reg_cd_cross_origin.as_bytes()),
        reg_cd_bad_cross_origin = slice_literal(reg_cd_bad_cross_origin.as_bytes()),
        auth_cd_cross_origin = slice_literal(auth_cd_cross_origin.as_bytes()),
        es_ad_at_37 = slice_literal(&es_ad_at_37),
        es_ad_at_trailing = slice_literal(&es_ad_at_trailing),
        es_sig_raw = slice_literal(&es_sig_raw),
        att_dup_fmt = slice_literal(&att_dup_fmt),
        att_dup_cose_alg = slice_literal(&att_dup_cose_alg),
        att_dup_cose_x = slice_literal(&att_dup_cose_x),
        att_bad_crv = slice_literal(&att_bad_crv),
        ed_att_with_y = slice_literal(&ed_att_with_y),
        att_non_empty_stmt = slice_literal(&att_non_empty_stmt),
    );
    let lines = run_passkey_program(&body);
    assert_eq!(
        lines,
        vec![
            "reg_cross_origin:origin",
            "reg_bad_cross_origin:malformed",
            "auth_cross_origin:origin",
            "auth_at_37:malformed",
            "auth_at_trailing:malformed",
            "auth_es_raw_sig:signature",
            "reg_dup_fmt:malformed",
            "reg_dup_cose_alg:malformed",
            "reg_dup_cose_x:malformed",
            "reg_bad_crv:malformed",
            "reg_ed_with_y:malformed",
            "reg_non_empty_stmt:malformed",
        ]
    );
}
