---
type: specification
title: JSON Web Tokens
description: std.jwt, with verify, which gives the claims of a token only when its signature, its time, its issuer, and its audience are all right.
status: built
built:
  - "`std.jwt`, written in Smith, with `verify(token, key, issuer: ..., audience: ...)` for HS256 and ES256, `Claims` (`subject`, `scopes`, `expires`, with a private field so it can be constructed only by `verify`), `Key` (`hmac: Secret[Slice[Byte]]` and `jwk: str`), and `JwtError` (`malformed`, `key`, `algorithm`, `signature`, `expired`, `early`, `issuer`, `audience`, with `Fmt`)"
  - "strict check order: three base64url parts with valid JSON header and claims, algorithm matching the key (`HS256` for `Key.hmac`, `ES256` for `Key.jwk`; `none`, mismatched, and unknown algorithms give `.err(.algorithm)`), P-256 JWK or JWK Set (`keys`) validation and `kid` selection (`kty == \"EC\"`, `crv == \"P-256\"`, optional `use == \"sig\"`, optional `alg == \"ES256\"`, 32-byte `x`/`y` validated by `std.p256.public_key`; missing `kid` or invalid JWK gives `.err(.key)`), signature verification (constant-time HMAC-SHA256 via `std.sha2.hmac_sha256` and `std.secret` for HS256; 64-byte raw `r || s` ECDSA P-256 over SHA-256 via `std.p256.verify` for ES256), `exp` and optional `nbf` checked against `std.time.Time`, `iss`, and `aud` as either a single string or a JSON array of strings"
---

# JSON Web Tokens

The module `std.jwt` reads a JSON Web Token, the signed text of RFC 7519 that says who a caller is. It has one way in, `verify`, which gives the claims of a token only when everything about it is right. No function gives the claims of a token that was not checked.

```
use std.jwt (Claims, JwtError, Key, verify)

fn who(token: str, key: Key) -> Result[Claims, JwtError] <Time, Alloc> {
  verify(token, key, issuer: "https://login.example.com", audience: "https://notes.example.com")
}
```

`who` gives `.ok` of the claims when the token was signed with the key, names that issuer and that audience, and is inside its time. It gives `.err` otherwise, and the error says which of these failed.

```
fn verify(token: str, key: Key; issuer: str, audience: str) -> Result[Claims, JwtError] <Time, Alloc>

struct Claims {
  subject: str
  scopes: List[str]
  expires: Instant
}

enum Key {
  hmac: Secret[Slice[Byte]]
  jwk: str
}

enum JwtError {
  malformed
  key
  algorithm
  signature
  expired
  early
  issuer
  audience
}
```

- `verify` checks in this order, and stops at the first that fails: the text is three parts of [base64 for an address](base64.md) with a header and claims that are JSON; the algorithm the header names is the one the key is for; for `Key.jwk`, the JWK or JWK Set selects one key (matching the header's `kid` when present) that is a valid EC P-256 signing key; the signature is that of the first two parts under the key; the time now, from [`time`](../language/effect-declarations.md), is before `exp` and not before `nbf`; `iss` is the issuer; `aud` is or holds the audience.
- A token whose header names the algorithm `none`, or any algorithm the key is not for, is `.err(.algorithm)`. The key says the algorithm and the token never does.
- `Claims` holds what a server acts on: `sub`, the scopes of `scope` cut at each space, and `exp`, which is an [`Instant`](time.md) as every time of the library is. Its fields are read and it is made only by `verify`.
- `Key` has two cases today: `hmac`, for HS256 with [`hmac_sha256`](sha2.md), and `jwk`, for ES256 with a P-256 JWK or JWK Set verified through [`std.p256`](p256.md). RS256 is a case it has not yet.

## The forms

| Written | Gives |
| --- | --- |
| `verify(token, key, issuer: i, audience: a)` | `.ok` of the claims of a token that is right in every way, or which way it is not |
