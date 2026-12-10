//! `std.oauth`: RFC 9728 Protected Resource Metadata, Bearer JWT verification
//! guard (`oauth`), and scope guard (`needs`) carrying `Identity`.

use smith::{check, lower, scalar};

use crate::Test;
use crate::sha256;

pub const ONCE: &[Test] = &[
    (
        "oauth_mcp_resource_server_metadata_and_token_guard",
        oauth_mcp_resource_server_metadata_and_token_guard,
    ),
    (
        "oauth_scopes_guard_with_needs",
        oauth_scopes_guard_with_needs,
    ),
    (
        "oauth_needs_before_identity_guard_is_refused",
        oauth_needs_before_identity_guard_is_refused,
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

fn run_printed(source: &str) -> Vec<String> {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    assert_eq!(scalar::check(&program), Ok(()));
    let passed = scalar::passes(&program);
    assert_eq!(scalar::check(&passed), Ok(()));
    let outcome = scalar::run(&passed);
    assert_eq!(outcome.status, 0);
    String::from_utf8(outcome.stdout)
        .expect("utf-8 stdout")
        .lines()
        .map(str::to_string)
        .collect()
}

/// First program of `oauth.md`: serves RFC 9728 metadata, rejects missing or
/// invalid tokens with 401 + `WWW-Authenticate` without running MCP tools, and
/// lets valid tokens reach the tool with `caller()` holding subject and scopes.
fn oauth_mcp_resource_server_metadata_and_token_guard() {
    let key = b"oauth-test-hs256-signing-key-32b";
    let wrong_key = b"wrong-hs256-signing-key-for-test";
    let header = r#"{"alg":"HS256","typ":"JWT"}"#;

    let valid_tok = sign_token(
        header,
        r#"{"sub":"ana","iss":"https://login.example.com","aud":"https://notes.example.com/mcp","exp":1700003600,"scope":"notes:read notes:write"}"#,
        key,
    );
    let wrong_aud_tok = sign_token(
        header,
        r#"{"sub":"ana","iss":"https://login.example.com","aud":"https://other.example.com/mcp","exp":1700003600,"scope":"notes:read"}"#,
        key,
    );
    let wrong_iss_tok = sign_token(
        header,
        r#"{"sub":"ana","iss":"https://evil.example.com","aud":"https://notes.example.com/mcp","exp":1700003600,"scope":"notes:read"}"#,
        key,
    );
    let expired_tok = sign_token(
        header,
        r#"{"sub":"ana","iss":"https://login.example.com","aud":"https://notes.example.com/mcp","exp":1699999999,"scope":"notes:read"}"#,
        key,
    );
    let wrong_sig_tok = sign_token(
        header,
        r#"{"sub":"ana","iss":"https://login.example.com","aud":"https://notes.example.com/mcp","exp":1700003600,"scope":"notes:read"}"#,
        wrong_key,
    );

    let source = format!(
        r#"use std.console (Console, print)
use std.http (Http, Identity, Request, Response, at, caller, get, routes)
use std.int (saturating_add)
use std.jwt (Key)
use std.list (freeze, push)
use std.mcp (mcp, tool)
use std.message (HeaderName, HeaderValue, Method, content, content_type)
use std.oauth (oauth)
use std.secret (secret)
use std.text (from_utf8)
use std.time (Instant, Time, instant)

struct Added {{
  owner: str
  scopes: List[str]
  text: str
}}

effect Store {{
  fn record_call()
  fn call_count() -> Nat
}}

fn with_store[T](body: fn() -> T <Store>) -> T {{
  mut n: Nat = 0
  Store(
    record_call: {{ n = saturating_add(n, 1) }},
    call_count: {{ n }},
    body: body,
  )
}}

fn fixed_time[T](at_time: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at_time }}, sleep: {{ span -> }}, body: body)
}}

fn health() -> str {{ "ok" }}

// Adds a note for the calling user.
fn add_note(
  // Text of the note.
  text: str,
) -> Added <Identity, Store, Alloc> {{
  record_call()
  who = caller()
  Added(owner: who.subject, scopes: who.scopes, text: text)
}}

fn server(key: Key) <Http, Time, Store, Alloc> {{
  with routes()
  get("/health", health)
  with oauth(
    issuer: "https://login.example.com",
    audience: "https://notes.example.com/mcp",
    key: key,
  )
  at("/mcp") {{
    with mcp(name: "notes", version: "1")
    tool(add_note)
  }}
}}

fn copy_req(r: Request) -> Request <Alloc> {{
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {{
    push(mut hs, r.headers[i])
  }}
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}}

fn find_www_auth(headers: List[(HeaderName, HeaderValue)]) -> str <Alloc> {{
  loop i in 0..headers.size {{
    (n, v) = headers[i]
    if "{{n}}" == "www-authenticate" {{
      return "{{v}}"
    }}
  }}
  ""
}}

fn summarize(r: Response) -> str <Store, Alloc> {{
  match r {{
    .headers_only(h) {{
      auth = find_www_auth(h.headers)
      "{{h.status}}|none|{{auth}}||{{call_count()}}"
    }}
    .with_body(w) {{
      ct = "{{content_type(w.body)}}"
      auth = find_www_auth(w.headers)
      body = match from_utf8(freeze(content(w.body))) {{
        .ok(t) {{ t }}
        .err(_) {{ "" }}
      }}
      "{{w.status}}|{{ct}}|{{auth}}|{{body}}|{{call_count()}}"
    }}
  }}
}}

fn ask(key: Key, method: Method, path: str, headers: take List[(str, str)], body: str) <Time, Store, Console, Alloc> {{
  req = Request(method: method, path: path, query: "", headers: headers, body: body)
  Http(
    request: {{ copy_req(req) }},
    send: fn(r) {{ print(summarize(r)) }},
    body: {{ server(key) }},
  )
}}

fn main() <Console, Alloc> {{
  key = Key.hmac(secret("oauth-test-hs256-signing-key-32b".bytes))
  with fixed_time(instant(1700000000000))
  with with_store()
  meta = "\"_meta\":\{{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":\{{\}}\}}"
  mcp_body = "\{{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":\{{\"name\":\"add_note\",\"arguments\":\{{\"text\":\"hello\"\}},{{meta}}\}}\}}"
  // 0: /health without auth
  ask(key, .get, "/health", [], "")
  // 1: RFC 9728 metadata at root well-known URI
  ask(key, .get, "/.well-known/oauth-protected-resource", [], "")
  // 2: RFC 9728 metadata at path-inserted well-known URI
  ask(key, .get, "/.well-known/oauth-protected-resource/mcp", [], "")
  // 3: /mcp with no token
  ask(key, .post, "/mcp", [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 4: /mcp with non-Bearer auth
  ask(key, .post, "/mcp", [("Authorization", "Basic dXNlcjpwYXNz"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 5: /mcp with wrong audience
  ask(key, .post, "/mcp", [("Authorization", {wrong_aud}), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 6: /mcp with wrong issuer
  ask(key, .post, "/mcp", [("Authorization", {wrong_iss}), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 7: /mcp with expired token
  ask(key, .post, "/mcp", [("Authorization", {expired}), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 8: /mcp with wrong signature
  ask(key, .post, "/mcp", [("Authorization", {wrong_sig}), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 9: /mcp with malformed token
  ask(key, .post, "/mcp", [("Authorization", "Bearer not-a-jwt"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
  // 10: /mcp with valid token -> reaches add_note, caller() has subject + scopes
  ask(key, .post, "/mcp", [("Authorization", {valid}), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")], mcp_body)
}}
"#,
        wrong_aud = smith_string_literal(&format!("Bearer {wrong_aud_tok}")),
        wrong_iss = smith_string_literal(&format!("Bearer {wrong_iss_tok}")),
        expired = smith_string_literal(&format!("Bearer {expired_tok}")),
        wrong_sig = smith_string_literal(&format!("Bearer {wrong_sig_tok}")),
        valid = smith_string_literal(&format!("Bearer {valid_tok}")),
    );

    let lines = run_printed(&source);
    assert_eq!(lines.len(), 11, "unexpected lines: {lines:#?}");

    // 0: /health
    assert_eq!(lines[0], "200|application/json||\"ok\"|0");

    // 1 & 2: RFC 9728 Protected Resource Metadata
    let expected_meta = r#"200|application/json||{"resource":"https://notes.example.com/mcp","authorization_servers":["https://login.example.com"],"bearer_methods_supported":["header"]}|0"#;
    assert_eq!(lines[1], expected_meta);
    assert_eq!(lines[2], expected_meta);

    // 3 & 4: missing / non-Bearer token -> 401 with resource_metadata, no error="invalid_token", tool never ran
    let expected_missing = r#"401|none|Bearer resource_metadata="https://notes.example.com/.well-known/oauth-protected-resource"||0"#;
    assert_eq!(lines[3], expected_missing);
    assert_eq!(lines[4], expected_missing);

    // 5..9: wrong audience, wrong issuer, expired, wrong signature, malformed -> 401 with resource_metadata + invalid_token, tool never ran
    let expected_invalid = r#"401|none|Bearer resource_metadata="https://notes.example.com/.well-known/oauth-protected-resource", error="invalid_token"||0"#;
    for (offset, line) in lines[5..=9].iter().enumerate() {
        assert_eq!(line, expected_invalid, "case {}", offset + 5);
    }

    // 10: valid token -> 200, tool ran once (count == 1), caller() has exact subject and scopes
    assert!(
        lines[10].starts_with("200|application/json||"),
        "unexpected line 10: {}",
        lines[10]
    );
    assert!(
        lines[10].ends_with("|1"),
        "expected tool call count 1: {}",
        lines[10]
    );
    assert!(
        lines[10].contains(
            r#""structuredContent":{"owner":"ana","scopes":["notes:read","notes:write"],"text":"hello"}"#
        ),
        "expected caller subject & scopes in structuredContent: {}",
        lines[10]
    );
}

/// Program of "Scopes" in `oauth.md`: caller without `notes:write` gets 403
/// naming `notes:write` at `POST /notes` without running the handler and 200 at
/// `GET /notes`; caller with `notes:write` gets 200 at both.
fn oauth_scopes_guard_with_needs() {
    let key = b"scope-test-hs256-signing-key-32b";
    let header = r#"{"alg":"HS256","typ":"JWT"}"#;

    let read_only_tok = sign_token(
        header,
        r#"{"sub":"reader","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"scope":"notes:read"}"#,
        key,
    );
    let read_write_tok = sign_token(
        header,
        r#"{"sub":"writer","iss":"https://login.example.com","aud":"https://notes.example.com","exp":1700003600,"scope":"notes:read notes:write"}"#,
        key,
    );

    let source = format!(
        r#"use std.console (Console, print)
use std.http (Http, Identity, Request, Response, caller, get, post, routes)
use std.int (saturating_add)
use std.jwt (Key)
use std.list (freeze, push)
use std.message (HeaderName, HeaderValue, Method, content)
use std.oauth (needs, oauth)
use std.secret (secret)
use std.text (from_utf8)
use std.time (Instant, Time, instant)

effect Store {{
  fn record_write()
  fn writes() -> Nat
}}

fn with_store[T](body: fn() -> T <Store>) -> T {{
  mut n: Nat = 0
  Store(
    record_write: {{ n = saturating_add(n, 1) }},
    writes: {{ n }},
    body: body,
  )
}}

fn fixed_time[T](at_time: Instant, body: fn() -> T <Time>) -> T {{
  Time(now: {{ at_time }}, sleep: {{ span -> }}, body: body)
}}

fn my_notes() -> str <Identity, Store> {{
  caller().subject
}}

fn add_note() -> str <Identity, Store> {{
  record_write()
  caller().subject
}}

fn server(key: Key) <Http, Time, Store, Alloc> {{
  with routes()
  with oauth(issuer: "https://login.example.com", audience: "https://notes.example.com", key: key)
  get("/notes", my_notes)
  with needs("notes:write")
  post("/notes", add_note)
}}

fn copy_req(r: Request) -> Request <Alloc> {{
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {{
    push(mut hs, r.headers[i])
  }}
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}}

fn find_www_auth(headers: List[(HeaderName, HeaderValue)]) -> str <Alloc> {{
  loop i in 0..headers.size {{
    (n, v) = headers[i]
    if "{{n}}" == "www-authenticate" {{
      return "{{v}}"
    }}
  }}
  ""
}}

fn summarize(r: Response) -> str <Store, Alloc> {{
  match r {{
    .headers_only(h) {{
      "{{h.status}}|{{find_www_auth(h.headers)}}||{{writes()}}"
    }}
    .with_body(w) {{
      body = match from_utf8(freeze(content(w.body))) {{
        .ok(t) {{ t }}
        .err(_) {{ "" }}
      }}
      "{{w.status}}|{{find_www_auth(w.headers)}}|{{body}}|{{writes()}}"
    }}
  }}
}}

fn ask(key: Key, method: Method, path: str, headers: take List[(str, str)]) <Time, Store, Console, Alloc> {{
  req = Request(method: method, path: path, query: "", headers: headers, body: "")
  Http(
    request: {{ copy_req(req) }},
    send: fn(r) {{ print(summarize(r)) }},
    body: {{ server(key) }},
  )
}}

fn main() <Console, Alloc> {{
  key = Key.hmac(secret("scope-test-hs256-signing-key-32b".bytes))
  with fixed_time(instant(1700000000000))
  with with_store()
  // 0: reader GET /notes -> 200
  ask(key, .get, "/notes", [("Authorization", {read_only})])
  // 1: reader POST /notes -> 403 naming notes:write + resource_metadata, handler does not run
  ask(key, .post, "/notes", [("Authorization", {read_only})])
  // 2: unauthenticated POST /notes -> 401 (not 403), handler does not run
  ask(key, .post, "/notes", [])
  // 3: writer GET /notes -> 200
  ask(key, .get, "/notes", [("Authorization", {read_write})])
  // 4: writer POST /notes -> 200, handler runs (writes becomes 1)
  ask(key, .post, "/notes", [("Authorization", {read_write})])
}}
"#,
        read_only = smith_string_literal(&format!("Bearer {read_only_tok}")),
        read_write = smith_string_literal(&format!("Bearer {read_write_tok}")),
    );

    let lines = run_printed(&source);
    assert_eq!(
        lines,
        vec![
            r#"200||"reader"|0"#,
            r#"403|Bearer error="insufficient_scope", scope="notes:write", resource_metadata="https://notes.example.com/.well-known/oauth-protected-resource"||0"#,
            r#"401|Bearer resource_metadata="https://notes.example.com/.well-known/oauth-protected-resource"||0"#,
            r#"200||"writer"|0"#,
            r#"200||"writer"|1"#,
        ]
    );
}

/// Writing `with needs(...)` before any guard that answers `Identity` (such as
/// `oauth` or `bearer`) is refused at compile time.
fn oauth_needs_before_identity_guard_is_refused() {
    let before_oauth = r#"use std.http (Http, post, routes)
use std.jwt (Key)
use std.oauth (needs, oauth)
use std.time (Time)

fn add_note() -> str { "ok" }

fn main(key: Key) <Http, Time, Alloc> {
  with routes()
  with needs("notes:write")
  with oauth(issuer: "https://login.example.com", audience: "https://notes.example.com", key: key)
  post("/notes", add_note)
}
"#;
    let before_bearer = r#"use std.http (Caller, Http, bearer, post, routes)
use std.oauth (needs)

fn check(token: str) -> Option[Caller] { Option.none }
fn add_note() -> str { "ok" }

fn main() <Http, Alloc> {
  with routes()
  with needs("notes:write")
  with bearer(check)
  post("/notes", add_note)
}
"#;

    for (label, source) in [
        ("needs before oauth", before_oauth),
        ("needs before bearer", before_bearer),
    ] {
        let Err(errors) = check(source.as_bytes()) else {
            panic!("expected compile error for `{label}`, but it compiled:\n{source}");
        };
        assert!(
            errors.iter().any(|e| e.message.contains("Identity")),
            "expected diagnostic mentioning Identity for `{label}`, got: {errors:?}"
        );
    }
}
