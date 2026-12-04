---
type: specification
title: Passkeys
description: std.passkey, which creates single-use challenges from Entropy and verifies WebAuthn Level 3 passkey registration and sign-in ceremonies for ES256 and EdDSA.
status: built
built:
  - "`Challenge` (without `Copy`), `challenge`, `challenge_bytes`, `challenge_text`, and `challenge_from_bytes`, drawing 32 unpredictable bytes from `Entropy` and spending each challenge at most once"
  - "`verify_registration`, accepting only `none` attestation with an empty `attStmt`, parsing `clientDataJSON`, CBOR `attestationObject`, `authData`, and COSE public keys for ES256 (`-7`) and EdDSA (`-8`), and returning `Registration`"
  - "`verify_authentication`, checking `clientDataJSON`, `authData`, `rpIdHash`, user presence and optional user verification flags, and the ES256 or EdDSA signature over `authData || sha256(clientDataJSON)`, and returning `Authentication`"
  - "`PasskeyError` with distinct cases for challenge, origin, relying party id hash, ceremony type, user presence, user verification, signature, algorithm, attestation, and malformed data, with `Fmt`"
---

# Passkeys

The module `std.passkey` implements the relying-party side of WebAuthn Level 3: creating single-use challenges, verifying passkey registration ceremonies, and verifying passkey sign-in ceremonies. It is written in Smith on top of [`std.cbor`](cbor.md), [`std.der`](der.md), [`std.p256`](p256.md), [`std.ed25519`](ed25519.md), [`std.sha2`](sha2.md), [`std.base64`](base64.md), [`std.json`](json.md), and [`std.entropy`](entropy.md).

Nothing in this module holds a long-term [`Secret`](secret.md): challenges are public one-time nonces sent to the browser, and public keys, authenticator data, client data, and signatures are all public.

```
use std.entropy (Entropy)
use std.passkey (Challenge, PasskeyError, Registration, challenge, challenge_text, verify_registration)

fn start() -> (Challenge, str) <Entropy, Alloc> {
  c = challenge()
  text = challenge_text(c)
  (c, text)
}

fn finish_register(
  c: take Challenge,
  client_data: Slice[Byte],
  attestation: Slice[Byte],
) -> Result[Registration, PasskeyError] <Alloc> {
  verify_registration(
    take c,
    client_data,
    attestation,
    rp_id: "example.com",
    origin: "https://example.com",
  )
}
```

## Challenges

```
pub struct Challenge

fn challenge() -> Challenge <Entropy, Alloc>
fn challenge_bytes(c: Challenge) -> [32]Byte
fn challenge_text(c: Challenge) -> str <Alloc>
fn challenge_from_bytes(bytes: Slice[Byte]) -> Result[Challenge, PasskeyError]
```

- `challenge()` draws 32 unpredictable bytes from [`Entropy`](entropy.md).
- `Challenge` has `without Copy` and private fields, so each value is used at most once: `verify_registration` and `verify_authentication` take it with `take`, spending it on the first call, while an abandoned ceremony can discard it.
- `challenge_text(c)` lends `c` and returns its unpadded base64url encoding to send to the browser. `challenge_bytes(c)` lends `c` and returns the 32 raw bytes.
- **Keeping and expiring challenges.** A server spans two HTTP requests per ceremony: one issues the challenge, and a later one receives the authenticator's response. The caller keeps the challenge bytes in its own session store with a short expiry (typically five minutes), deletes the stored entry as soon as a response arrives, and restores a single-use `Challenge` with `challenge_from_bytes` to pass to verification. Deleting on read ensures a challenge is never checked twice even across requests.

## Registration

```
pub enum PublicKey {
  es256: P256PublicKey
  eddsa: Ed25519PublicKey
}

pub struct Registration {
  pub credential_id: Slice[Byte]
  pub public_key: PublicKey
  pub backed_up: bool
  pub sign_count: u32
}

fn verify_registration(
  challenge: take Challenge,
  client_data_json: Slice[Byte],
  attestation_object: Slice[Byte];
  rp_id: str,
  origin: str,
  require_user_verification: bool = false,
) -> Result[Registration, PasskeyError] <Alloc>
```

`verify_registration` checks:

- `client_data_json` is valid UTF-8 JSON with `type` equal to `"webauthn.create"`, `challenge` equal to the unpadded base64url encoding of `challenge`, `origin` equal to `origin`, and `crossOrigin` omitted or `false`.
- `attestation_object` is a CBOR map with no duplicate keys whose `fmt` is `"none"`, whose `attStmt` is an empty map, and whose `authData` is a byte string of at least 55 bytes.
- `rpIdHash` (bytes `0..32` of `authData`) equals `sha256(rp_id.bytes)`.
- The user presence (`UP`) flag is set, and when `require_user_verification` is `true`, the user verification (`UV`) flag is set. If the backup state (`BS`) flag is set, the backup eligibility (`BE`) flag must also be set.
- The attested credential data (`AT`) flag is set, `credential_id` is non-empty, and the COSE public key is a CBOR map with no duplicate keys for either ES256 (`alg = -7`, `kty = 2`, `crv = 1`, validated by `std.p256.public_key`) or EdDSA (`alg = -8`, `kty = 1`, `crv = 6`, no `y`, validated by `std.ed25519.public_key`). Any other COSE algorithm is refused with `.algorithm`.

**Why only `none` attestation.** Attestation statements other than `none` bind a credential to a hardware manufacturer's certificate chain, which requires maintaining a changing FIDO Metadata Service root list, raises user-tracking concerns, and is omitted or stripped by browsers and synced passkey managers anyway. Relying parties for passkeys do not need hardware attestation: possession of the credential's private key is proven on every subsequent sign-in.

## Sign-in

```
pub struct Authentication {
  pub backed_up: bool
  pub sign_count: u32
}

fn verify_authentication(
  challenge: take Challenge,
  public_key: PublicKey,
  client_data_json: Slice[Byte],
  authenticator_data: Slice[Byte],
  signature: Slice[Byte];
  rp_id: str,
  origin: str,
  require_user_verification: bool = false,
) -> Result[Authentication, PasskeyError] <Alloc>
```

`verify_authentication` checks:

- `client_data_json` is valid UTF-8 JSON with `type` equal to `"webauthn.get"`, `challenge` equal to the unpadded base64url encoding of `challenge`, `origin` equal to `origin`, and `crossOrigin` omitted or `false`.
- `authenticator_data` is at least 37 bytes, its `rpIdHash` equals `sha256(rp_id.bytes)`, the `UP` flag is set, the `UV` flag is set when `require_user_verification` is `true`, `BS` is not set without `BE`, and the `AT` flag is not set.
- `signature` is a valid ES256 (ASN.1 DER) or EdDSA signature under `public_key` over `authenticator_data || sha256(client_data_json)`.

Storing credentials and checking `sign_count` are left to the caller. Per WebAuthn Level 3 §7.2 step 21, if either the stored `sign_count` or the new `sign_count` is greater than `0`, the new `sign_count` must be strictly greater than the stored `sign_count` (both `0` is allowed; an equal non-zero value or rollback signals a possible cloned authenticator).

## Errors

```
pub enum PasskeyError {
  challenge
  origin: str
  rp_id_hash
  ceremony_type: str
  user_presence
  user_verification
  signature
  algorithm: Int
  attestation: str
  malformed: str
}
```

| Case | Meaning |
| --- | --- |
| `.challenge` | `clientDataJSON.challenge` does not match the expected challenge |
| `.origin(got)` | `clientDataJSON.origin` does not match the expected origin or `crossOrigin` is `true` |
| `.rp_id_hash` | `authData` relying party id hash does not match `sha256(rp_id)` |
| `.ceremony_type(got)` | `clientDataJSON.type` is not `"webauthn.create"` or `"webauthn.get"` |
| `.user_presence` | The `UP` flag in `authData` is not set |
| `.user_verification` | `require_user_verification` is `true` and the `UV` flag is not set |
| `.signature` | The ES256 (ASN.1 DER) or EdDSA assertion signature is invalid |
| `.algorithm(alg)` | The COSE public key uses an algorithm other than ES256 (`-7`) or EdDSA (`-8`) |
| `.attestation(fmt)` | The attestation format is not `"none"` |
| `.malformed(reason)` | Malformed JSON, UTF-8, CBOR, `authData`, key encoding, `attStmt`, or challenge length |

## The forms

| Written | Gives |
| --- | --- |
| `challenge()` | A fresh 32-byte single-use `Challenge` from `Entropy` |
| `challenge_bytes(c)`, `challenge_text(c)` | The raw 32 bytes or unpadded base64url text of `c` without consuming it |
| `challenge_from_bytes(bytes)` | `.ok(Challenge)` from 32 stored bytes, or `.err(.malformed)` |
| `verify_registration(take c, client_data, attestation, rp_id: rp, origin: o)` | `.ok(Registration)` or the `PasskeyError` naming which check failed |
| `verify_authentication(take c, pk, client_data, auth_data, sig, rp_id: rp, origin: o)` | `.ok(Authentication)` or the `PasskeyError` naming which check failed |
