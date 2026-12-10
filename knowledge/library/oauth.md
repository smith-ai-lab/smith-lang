---
type: specification
title: OAuth
description: std.oauth, with which a server is an OAuth resource server, as a Model Context Protocol server on the network is: it says which authorization server to use and lets in only a request with a token from it.
status: built
built:
  - "`std.oauth`, written in Smith, with `oauth(issuer: ..., audience: ..., key: ...)` and `needs(scope)`"
  - "`oauth` serves `GET /.well-known/oauth-protected-resource` (and the path-inserted RFC 9728 well-known URI when `audience` has a path) with status 200 and `application/json` Protected Resource Metadata naming `resource`, `authorization_servers`, and `bearer_methods_supported`"
  - "`oauth` guards subsequent routes by verifying `Authorization: Bearer <token>` via `std.jwt.verify` against `key`, `issuer`, and `audience` under `<Time>`, answering 401 with `WWW-Authenticate: Bearer resource_metadata=\"...\"` (and `error=\"invalid_token\"` when a Bearer token was sent and rejected) without running guarded routes, and answering `std.http.Identity` with `Caller(subject, scopes)` when valid"
  - "`needs(scope)` carries `std.http.Identity` (so writing it before a guard that answers `Identity` is refused at compile time), lets routes run when `caller().scopes` contains `scope`, and otherwise answers 403 with `WWW-Authenticate: Bearer error=\"insufficient_scope\", scope=\"...\"` (enriched with `resource_metadata=\"...\"` under `oauth`) without running the route"
---

# OAuth

The module `std.oauth` makes an HTTP server an OAuth resource server: a server that issues no token and lets in only a request that carries one from an authorization server it names. It is what the Model Context Protocol asks of a server on the network, and it is one [guard](http.md#who-may-call).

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

## What oauth does

`oauth` is written with [`with`](../language/with.md) and guards the routes after it, as `bearer` does. It does three things.

- **It says where to get a token.** It answers `/.well-known/oauth-protected-resource`, with the document of RFC 9728 that names the audience as the resource and the issuer as its authorization server, so a client that knows nothing of the server finds where to ask.
- **It turns away a request with no token that is right.** Such a request is answered 401, with the header `WWW-Authenticate: Bearer resource_metadata="<address>"`, which gives the address of that document, and with `error="invalid_token"` in it when a token was sent and is not right. A token is right when [`verify`](jwt.md) gives its claims for the key, the issuer, and the audience. A token for another audience is not right, so one meant for another server is not taken.
- **It answers `identity`.** For a request it lets in, [`caller()`](http.md#who-may-call) is the subject and the scopes of the token.

`oauth` reads no code and knows nothing of what it guards: it guards an HTML page as it guards a server of messages.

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

`needs` carries `identity`, so it is written after a guard that answers it and is refused before one.

## What is not here

- The key is given to `oauth`. Reading the keys of an authorization server from its address, as most servers do, needs a request out to it, which no effect of the library makes yet.
- A key is a [`Key`](jwt.md) of `std.jwt`, which has the one case it has.
- `std.oauth` is not an authorization server: it signs nothing, registers no client, and shows no page to a user.

## The forms

| Written | Is |
| --- | --- |
| `with oauth(issuer: i, audience: a, key: k)` | The routes after it, reached only with a token from `i` for `a`, with `identity` answered |
| `with needs(scope)` | The routes after it, reached only by a caller whose token has the scope |
