---
type: specification
title: Authenticated encryption and HKDF
description: std.aead, with HKDF-SHA256, ChaCha20-Poly1305, XChaCha20-Poly1305, AES-256-GCM, and constant-time comparison.
status: built
built:
  - "`hkdf_extract`, `hkdf_expand`, and `hkdf_sha256` implementing RFC 5869 HKDF-SHA256 over `std.sha2.hmac_sha256`"
  - "`chacha20_poly1305_seal` and `chacha20_poly1305_open` implementing RFC 8439 ChaCha20-Poly1305 (32-byte key, 12-byte nonce, 16-byte tag)"
  - "`xchacha20_poly1305_seal`, `xchacha20_poly1305_open`, `xchacha20_poly1305_seal_random`, and `xchacha20_poly1305_open_prefixed` implementing draft-irtf-cfrg-xchacha XChaCha20-Poly1305 (32-byte key, 24-byte nonce, 16-byte tag)"
  - "`aes256_gcm_seal`, `aes256_gcm_open`, `aes256_gcm_seal_random`, and `aes256_gcm_open_prefixed` implementing NIST SP 800-38D AES-256-GCM (32-byte key, 12-byte nonce, 16-byte GHASH tag)"
  - "`ct_eq` constant-time byte-list comparison via `std.secret`, used to verify all authentication tags before decrypting, and `Error` with `Fmt`"
---

# Authenticated encryption and HKDF

The module `std.aead` holds authenticated symmetric encryption (AEAD) and key derivation, written in pure Smith with no external dependencies:

- **HKDF-SHA256** (RFC 5869), built on [`std.sha2`](sha2.md) `hmac_sha256`.
- **ChaCha20-Poly1305** (RFC 8439, 32-byte key, 12-byte nonce, 16-byte tag).
- **XChaCha20-Poly1305** (draft-irtf-cfrg-xchacha, 32-byte key, 24-byte nonce safe for random generation, 16-byte tag).
- **AES-256-GCM** (FIPS 197 and NIST SP 800-38D, 32-byte key, 12-byte nonce, 16-byte GHASH tag).

All `open` functions verify the 16-byte authentication tag in constant time via [`Secret`](secret.md) before decrypting and returning plaintext. Random-nonce helpers draw fresh nonces from [`Entropy`](entropy.md) and prepend the nonce to the ciphertext and tag.

```
enum Error {
  invalid_key_length: Nat
  invalid_nonce_length: Nat
  invalid_prk_length: Nat
  output_too_long: Nat
  input_too_long: Nat
  ciphertext_too_short: Nat
  authentication_failed
}

fn ct_eq(a: List[u8], b: List[u8]) -> bool

fn hkdf_extract(salt: List[u8], ikm: List[u8]) -> List[u8] <Alloc>
fn hkdf_expand(prk: List[u8], info: List[u8], len: Nat) -> Result[List[u8], Error] <Alloc>
fn hkdf_sha256(salt: List[u8], ikm: List[u8], info: List[u8], len: Nat) -> Result[List[u8], Error] <Alloc>

fn chacha20_poly1305_seal(key: List[u8], nonce: List[u8], aad: List[u8], plaintext: List[u8]) -> Result[List[u8], Error] <Alloc>
fn chacha20_poly1305_open(key: List[u8], nonce: List[u8], aad: List[u8], ciphertext_and_tag: List[u8]) -> Result[List[u8], Error] <Alloc>

fn xchacha20_poly1305_seal(key: List[u8], nonce: List[u8], aad: List[u8], plaintext: List[u8]) -> Result[List[u8], Error] <Alloc>
fn xchacha20_poly1305_open(key: List[u8], nonce: List[u8], aad: List[u8], ciphertext_and_tag: List[u8]) -> Result[List[u8], Error] <Alloc>
fn xchacha20_poly1305_seal_random(key: List[u8], aad: List[u8], plaintext: List[u8]) -> Result[List[u8], Error] <Entropy, Alloc>
fn xchacha20_poly1305_open_prefixed(key: List[u8], aad: List[u8], nonce_ciphertext_and_tag: List[u8]) -> Result[List[u8], Error] <Alloc>

fn aes256_gcm_seal(key: List[u8], nonce: List[u8], aad: List[u8], plaintext: List[u8]) -> Result[List[u8], Error] <Alloc>
fn aes256_gcm_open(key: List[u8], nonce: List[u8], aad: List[u8], ciphertext_and_tag: List[u8]) -> Result[List[u8], Error] <Alloc>
fn aes256_gcm_seal_random(key: List[u8], aad: List[u8], plaintext: List[u8]) -> Result[List[u8], Error] <Entropy, Alloc>
fn aes256_gcm_open_prefixed(key: List[u8], aad: List[u8], nonce_ciphertext_and_tag: List[u8]) -> Result[List[u8], Error] <Alloc>
```

## The forms

| Written | Gives |
| --- | --- |
| `ct_eq(a, b)` | Whether two byte lists are equal, inspected in constant time when lengths match |
| `hkdf_extract(salt, ikm)` | 32-byte PRK; empty `salt` is treated as 32 zero bytes |
| `hkdf_expand(prk, info, len)` | `len` bytes of OKM (`len <= 8160`, `prk.size >= 32`) |
| `hkdf_sha256(salt, ikm, info, len)` | Extract then expand in one call |
| `chacha20_poly1305_seal(key, nonce, aad, pt)` | `ciphertext \|\| tag` (12-byte nonce) |
| `chacha20_poly1305_open(key, nonce, aad, ct_tag)` | Plaintext after constant-time tag check |
| `xchacha20_poly1305_seal(key, nonce, aad, pt)` | `ciphertext \|\| tag` (24-byte nonce) |
| `xchacha20_poly1305_open(key, nonce, aad, ct_tag)` | Plaintext after constant-time tag check |
| `xchacha20_poly1305_seal_random(key, aad, pt)` | `nonce \|\| ciphertext \|\| tag` with 24 random bytes from `Entropy` |
| `xchacha20_poly1305_open_prefixed(key, aad, blob)` | Plaintext from `24-byte nonce \|\| ciphertext \|\| tag` |
| `aes256_gcm_seal(key, nonce, aad, pt)` | `ciphertext \|\| tag` (12-byte nonce) |
| `aes256_gcm_open(key, nonce, aad, ct_tag)` | Plaintext after constant-time tag check |
| `aes256_gcm_seal_random(key, aad, pt)` | `nonce \|\| ciphertext \|\| tag` with 12 random bytes from `Entropy` |
| `aes256_gcm_open_prefixed(key, aad, blob)` | Plaintext from `12-byte nonce \|\| ciphertext \|\| tag` |
