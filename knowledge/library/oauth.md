---
type: specification
title: OAuth
description: std.oauth, with which a server is an OAuth resource server or an OAuth 2.1 authorization server for Model Context Protocol clients: it announces its metadata, registers clients, approves grants with PKCE S256 and rotating refresh tokens, and lets in only a request with a valid token.
status: built
built:
  - "`std.oauth`, written in Smith, with `oauth(issuer: ..., audience: ..., key: ...)` and `needs(scope)`"
  - "`oauth` serves `GET /.well-known/oauth-protected-resource` (and the path-inserted RFC 9728 well-known URI when `audience` has a path) with status 200 and `application/json` Protected Resource Metadata naming `resource`, `authorization_servers`, and `bearer_methods_supported`"
  - "`oauth` guards subsequent routes by verifying `Authorization: Bearer <token>` via `std.jwt.verify` against `key`, `issuer`, and `audience` under `<Time>`, answering 401 with `WWW-Authenticate: Bearer resource_metadata=\"...\"` (and `error=\"invalid_token\"` when a Bearer token was sent and rejected) without running guarded routes, and answering `std.http.Identity` with `Caller(subject, scopes)` when valid"
  - "`needs(scope)` carries `std.http.Identity` (so writing it before a guard that answers `Identity` is refused at compile time), lets routes run when `caller().scopes` contains `scope`, and otherwise answers 403 with `WWW-Authenticate: Bearer error=\"insufficient_scope\", scope=\"...\"` (enriched with `resource_metadata=\"...\"` under `oauth` or `authorization_server`) without running the route"
  - "`AuthServer`, `auth_server(issuer, resource)`, `AuthRequest`, `Approval`, `RegisteredClient`, `register_client_metadata(mut server, client_id_url, document_json)`, `verify_token(server, token; resource: ...)`, and `authorization_server(mut server, approve)`"
  - "`authorization_server` serves RFC 8414 `GET /.well-known/oauth-authorization-server` and RFC 9728 `GET /.well-known/oauth-protected-resource`, registers clients by RFC 7591 `POST /register` (and `register_client_metadata` for URL-based Client Metadata Documents), runs `GET /authorize` with PKCE `S256` only and the program-supplied `approve` function, runs `POST /token` with single-use expiring codes and rotating refresh tokens whose reuse revokes the entire grant, generates every code and token from `std.entropy` and stores only SHA-256 hashes as `Secret`, binds every token to one `resource`, answers every rule violation with an RFC 6749 JSON `{\"error\":\"...\"}` that echoes nothing it was sent, and guards subsequent routes by verifying Bearer tokens against `server` for `server.resource`"
---

# OAuth

The module `std.oauth` gives an HTTP server both sides of OAuth for the Model Context Protocol: a resource server that lets in only requests carrying a token from an authorization server it names, and an OAuth 2.1 authorization server that registers clients, runs the authorization code and refresh token grants, and checks the opaque tokens it issued.

## Resource server

`oauth` makes a server a resource server that issues no token of its own. It is one [guard](http.md#who-may-call).

```
use std.http (at, get, routes)
use std.jwt (Key)
use std.mcp (mcp, tool)
use std.oauth (oauth)

fn main(key: Key) <Http, Time, store, Alloc> {
  with routes()
  get("/health", health)
  with oauth(
    issuer: "https://login.example.com",
    audience: "https://notes.example.com/mcp",
    key: key,
  )
  at("/mcp") {
    with mcp(name: "notes", version: "1")
    tool(add_note)
  }
}
```

The server of messages at `/mcp` is reached only with a token that `https://login.example.com` signed for `https://notes.example.com/mcp`. Nothing of this is written in `mcp` or in a tool, as [MCP](mcp.md#who-may-call) says.

### What oauth does

`oauth` is written with [`with`](../language/with.md) and guards the routes after it, as `bearer` does. It does three things.

- **It says where to get a token.** It answers `/.well-known/oauth-protected-resource`, with the document of RFC 9728 that names the audience as the resource and the issuer as its authorization server, so a client that knows nothing of the server finds where to ask.
- **It turns away a request with no token that is right.** Such a request is answered 401, with the header `WWW-Authenticate: Bearer resource_metadata="<address>"`, which gives the address of that document, and with `error="invalid_token"` in it when a token was sent and is not right. A token is right when [`verify`](jwt.md) gives its claims for the key, the issuer, and the audience. A token for another audience is not right, so one meant for another server is not taken.
- **It answers `identity`.** For a request it lets in, [`caller()`](http.md#who-may-call) is the subject and the scopes of the token.

`oauth` reads no code and knows nothing of what it guards: it guards an HTML page as it guards a server of messages.

## Authorization server

`authorization_server` runs an OAuth 2.1 authorization server for MCP clients and guards the routes after it with the opaque tokens it issued. Its state lives in an `AuthServer` created by `auth_server(issuer, resource)` whose fields are private so codes and tokens stay hashed and opaque.

```
use std.http (at, get, routes)
use std.mcp (mcp, tool)
use std.oauth (Approval, AuthRequest, AuthServer, auth_server, authorization_server)

fn approve(req: AuthRequest) -> Option[Approval] <Alloc> {
  // The program signs the person in and asks whether to approve `req`.
  Option.some(Approval(subject: "ana", scopes: copy_scopes(req.scopes)))
}

fn server(auth: mut AuthServer) <Http, Time, Entropy, store, Alloc> {
  with routes()
  get("/health", health)
  authorization_server(mut auth, approve) {
    at("/mcp") {
      with mcp(name: "notes", version: "1")
      tool(add_note)
    }
  }
  ()
}
```

Where a person signs in and approves a client is the program's, not the library's: the program passes `approve: fn(req: AuthRequest) -> Option[Approval]` to `authorization_server`. Returning `.some(Approval(subject, scopes))` issues a single-use authorization code; returning `.none` refuses the request with `access_denied`.

### What authorization_server does

- **Discovery metadata.** Serves `GET /.well-known/oauth-authorization-server` (RFC 8414) naming `issuer`, `authorization_endpoint`, `token_endpoint`, `registration_endpoint`, `response_types_supported: ["code"]`, `grant_types_supported: ["authorization_code", "refresh_token"]`, `code_challenge_methods_supported: ["S256"]`, and `token_endpoint_auth_methods_supported: ["none"]`, as well as `GET /.well-known/oauth-protected-resource` (RFC 9728).
- **Client registration.** Serves RFC 7591 dynamic registration at `POST /register`, generating a client ID from [`std.entropy`](entropy.md) and checking that `redirect_uris` is non-empty and valid. A URL-based Client Metadata Document is registered with `register_client_metadata(mut auth, client_id_url, document_json)`, which checks that `client_id_url` is an `https://` URL with a path matching the document's `client_id`.
- **Authorization code grant with PKCE S256 only.** `GET /authorize` checks that `client_id` is registered, `redirect_uri` is an exact match for that client, `response_type` is `"code"`, `code_challenge_method` is `"S256"` (refusing missing or `"plain"` PKCE), `code_challenge` is a 32-byte base64url digest, and `resource` is a valid URI. Every code is 32 random bytes from `Entropy`, stored only as a SHA-256 hash wrapped in [`Secret`](secret.md), used at most once, and expires after 300 seconds.
- **Token exchange and refresh rotation.** `POST /token` accepts `grant_type=authorization_code` (verifying the code hash and `base64url(SHA-256(code_verifier)) == code_challenge` in constant time, single-use, expiry, and `resource` binding) and `grant_type=refresh_token`. Every refresh rotates to a fresh access token and refresh token; presenting a previously rotated refresh token a second time ends the entire grant, revoking its active access and refresh tokens.
- **Opaque token verification and resource binding.** Every access token and refresh token is 32 random bytes from `Entropy`, kept only as a `Secret` SHA-256 hash, and bound to one `resource`. `verify_token(auth, token, resource: ...)` checks the hash in constant time, revocation, expiry, and exact resource match, so a token issued for one resource is refused for another.
- **RFC 6749 errors without echoing.** Every rule violation returns HTTP 400 with `Cache-Control: no-store` and a JSON body `{"error":"..."}` naming only the standard RFC 6749 / RFC 7591 / RFC 8707 error code, never echoing any secret, code, token, or request value it was sent.

## Scopes

`needs` guards the routes after it with a scope, and answers 403 to a caller whose token has not got it, with the header `WWW-Authenticate: Bearer error="insufficient_scope", scope="<the scope that is missing>"` and the address of the document.

```
use std.oauth (needs, oauth)

fn main(key: Key) <Http, Time, store, Alloc> {
  with routes()
  with oauth(issuer: "https://login.example.com", audience: "https://notes.example.com", key: key)
  get("/notes", my_notes)
  with needs("notes:write")
  post("/notes", add_note)
}
```

`needs` carries `identity`, so it is written after a guard that answers it (`oauth` or `authorization_server`) and is refused before one.

## What is not here

- Reading the keys of an authorization server from its address, as most resource servers do, needs a request out to it, which `oauth` does not make; the key is given to `oauth`.
- A key for `oauth` is a [`Key`](jwt.md) of `std.jwt`, which has the cases it has.
- Grants other than `authorization_code` and `refresh_token`, client secrets, JWT access tokens issued by `authorization_server`, and sign-in pages (which belong to the program's `approve` function).

## The forms

| Written | Is |
| --- | --- |
| `with oauth(issuer: i, audience: a, key: k)` | The routes after it, reached only with a JWT from `i` for `a`, with `identity` answered |
| `auth_server(issuer, resource)` | A new `AuthServer` holding registered clients, hashed codes, and hashed token grants |
| `register_client_metadata(mut s, url, doc)` | Registers a client from its URL-based Client Metadata Document JSON |
| `with authorization_server(mut s, approve)` | Serves RFC 8414/9728 metadata, `/register`, `/authorize`, and `/token`, and guards the routes after it with opaque tokens from `s` |
| `verify_token(s, token, resource: r)` | Checks an opaque access token against `s` for `r`, giving `Option[Caller]` |
| `with needs(scope)` | The routes after it, reached only by a caller whose token has the scope |
