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
    (
        "oauth_authorization_server_metadata_registration_and_pkce_flow",
        oauth_authorization_server_metadata_registration_and_pkce_flow,
    ),
    (
        "oauth_refresh_token_rotation_and_reuse_revokes_grant",
        oauth_refresh_token_rotation_and_reuse_revokes_grant,
    ),
    (
        "oauth_rule_violations_return_rfc6749_errors_without_echoing",
        oauth_rule_violations_return_rfc6749_errors_without_echoing,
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

/// Shared Smith harness for authorization server tests: mutable mock clock,
/// deterministic counting `Entropy`, HTTP request runner returning
/// `(status, location, cache_control, body)`, and JSON helpers for parsing
/// `/register` and `/token` responses.
fn auth_server_harness() -> &'static str {
    r#"use std.console (Console, print)
use std.deserialize (ReadError)
use std.entropy (Entropy)
use std.http (Http, Identity, Request, Response, caller, get, post, routes)
use std.json (from_json)
use std.list (freeze, push)
use std.message (HeaderName, HeaderValue, Method, content)
use std.oauth (Approval, AuthRequest, AuthServer, RegisteredClient, auth_server, authorization_server, needs, register_client_metadata, verify_token)
use std.text (from_utf8)
use std.time (Instant, Time, instant)

struct Reply {
  status: 100..600
  location: str
  cache_control: str
  body: str
}

struct TokenBody {
  access_token: str
  token_type: str
  expires_in: u64
  refresh_token: str
  scope: str
}

effect Clock {
  fn set_time(t: Instant)
  fn get_time() -> Instant
}

fn with_clock[T](start: Instant, body: fn() -> T <Clock, Time>) -> T {
  mut current = start
  Clock(
    set_time: fn(t) { current = t },
    get_time: { current },
    body: {
      Time(
        now: { get_time() },
        sleep: { span -> },
        body: body,
      )
    },
  )
}

fn counting_entropy[T](body: fn() -> T <Entropy>) -> T <Alloc> {
  mut seq: Byte = 1
  Entropy(
    fill: fn(bytes: mut List[Byte]) {
      mut made: List[Byte] = []
      loop i in 0..bytes.size {
        push(mut made, seq)
        seq = if seq < 250 { seq + 1 } else { 1 }
      }
      bytes = made
    },
    body: body,
  )
}

fn copy_scopes(xs: List[str]) -> List[str] <Alloc> {
  mut made: List[str] = []
  loop i in 0..xs.size {
    push(mut made, xs[i])
  }
  made
}

fn copy_req(r: Request) -> Request <Alloc> {
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {
    push(mut hs, r.headers[i])
  }
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}

fn header_val(headers: List[(HeaderName, HeaderValue)], wanted: str) -> str <Alloc> {
  loop i in 0..headers.size {
    (n, v) = headers[i]
    if "{n}" == wanted {
      return "{v}"
    }
  }
  ""
}

fn to_reply(r: Response) -> Reply <Alloc> {
  match r {
    .headers_only(h) {
      Reply(
        status: h.status,
        location: header_val(h.headers, "location"),
        cache_control: header_val(h.headers, "cache-control"),
        body: "",
      )
    }
    .with_body(w) {
      body = match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_) { "" }
      }
      Reply(
        status: w.status,
        location: header_val(w.headers, "location"),
        cache_control: header_val(w.headers, "cache-control"),
        body: body,
      )
    }
  }
}

fn extract_code(location: str) -> str {
  // Finds `code=` in a redirect location and slices up to `&` or end.
  mut start: Nat = location.size
  loop i in 0..location.size {
    if start == location.size and i + 5 <= location.size {
      if location[i] == 'c' and location[i + 1] == 'o' and location[i + 2] == 'd' and location[i + 3] == 'e' and location[i + 4] == '=' {
        start = i + 5
      }
    }
  }
  if start >= location.size { return "" }
  mut end: Nat = location.size
  loop i in start..location.size {
    if end == location.size and location[i] == '&' {
      end = i
    }
  }
  if start <= end and end <= location.size {
    match from_utf8(location.bytes[start..end]) {
      .ok(t) { t }
      .err(_) { "" }
    }
  } else {
    ""
  }
}

fn my_notes() -> str <Identity, Alloc> {
  who = caller()
  "{who.subject}"
}

fn write_note() -> str <Identity, Alloc> {
  who = caller()
  "wrote:{who.subject}"
}

fn parse_client(body: str) -> RegisteredClient <Alloc> {
  parsed: Result[RegisteredClient, ReadError] = from_json(body)
  match parsed {
    .ok(c) { c }
    .err(_) {
      RegisteredClient(
        client_id: "",
        client_name: "",
        redirect_uris: [],
        grant_types: [],
        response_types: [],
        token_endpoint_auth_method: "",
      )
    }
  }
}

fn parse_token(body: str) -> TokenBody <Alloc> {
  parsed: Result[TokenBody, ReadError] = from_json(body)
  match parsed {
    .ok(t) { t }
    .err(_) { TokenBody(access_token: "", token_type: "", expires_in: 0, refresh_token: "", scope: "") }
  }
}
"#
}

/// RFC 8414 & RFC 9728 metadata, RFC 7591 dynamic registration, Client Metadata
/// Document registration, approval & denial via program-supplied `approve`,
/// full PKCE S256 authorization code grant, protected route access with
/// `caller()` and `needs`, and resource binding.
fn oauth_authorization_server_metadata_registration_and_pkce_flow() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = base64url_encode(&unhex(&sha256::hex(verifier.as_bytes())));

    let source = format!(
        r#"{harness}
fn approve_unless_deny(req: AuthRequest) -> Option[Approval] <Alloc> {{
  match req.state {{
    .some(st) {{
      if st == "deny" {{ return Option.none }}
    }}
    .none {{ }}
  }}
  Option.some(Approval(subject: "ana", scopes: copy_scopes(req.scopes)))
}}

fn ask(
  auth: take AuthServer,
  method: Method,
  path: str,
  query: str,
  headers: take List[(str, str)],
  body: str,
) -> (AuthServer, Reply) <Time, Entropy, Alloc> {{
  req = Request(method: method, path: path, query: query, headers: headers, body: body)
  mut s = auth
  mut got = Reply(status: 500, location: "", cache_control: "", body: "")
  Http(
    request: {{ copy_req(req) }},
    send: fn(r) {{ got = to_reply(r) }},
    body: {{
      with routes()
      authorization_server(mut s, approve_unless_deny) {{
        get("/notes", my_notes)
        with needs("notes:write")
        post("/notes", write_note)
      }}
      ()
    }},
  )
  (s, got)
}}

fn main() <Console, Alloc> {{
  with counting_entropy()
  with with_clock(instant(1700000000000))
  a0 = auth_server("https://auth.example.com", "https://notes.example.com/mcp")

  // 0: RFC 8414 Authorization Server Metadata
  (a1, as_meta) = ask(take a0, .get, "/.well-known/oauth-authorization-server", "", [], "")
  print("{{as_meta.status}}|{{as_meta.body}}")

  // 1: RFC 9728 Protected Resource Metadata
  (a2, pr_meta) = ask(take a1, .get, "/.well-known/oauth-protected-resource", "", [], "")
  print("{{pr_meta.status}}|{{pr_meta.body}}")

  // 2: RFC 7591 registration rejects empty redirect_uris
  (a3, bad_reg) = ask(take a2, .post, "/register", "", [], "\{{\"redirect_uris\":[]\}}")
  print("{{bad_reg.status}}|{{bad_reg.body}}")

  // 3: RFC 7591 dynamic client registration succeeds with 201
  (a4_in, reg) = ask(take a3, .post, "/register", "", [], "\{{\"redirect_uris\":[\"http://127.0.0.1:8080/cb\"],\"client_name\":\"MCP CLI\"\}}")
  client = parse_client(reg.body)
  print("{{reg.status}}|{{client.client_id.size > 0}}|{{client.client_name}}|{{client.token_endpoint_auth_method}}")

  // 4: Client Metadata Document registration (valid + invalid)
  mut a4 = a4_in
  cmd_doc = "\{{\"client_id\":\"https://client.example.com/oauth.json\",\"client_name\":\"Doc Client\",\"redirect_uris\":[\"http://127.0.0.1:9090/cb\"]\}}"
  cmd_ok = register_client_metadata(mut a4, "https://client.example.com/oauth.json", cmd_doc)
  cmd_bad = register_client_metadata(mut a4, "http://client.example.com/oauth.json", cmd_doc)
  ok_str = match cmd_ok {{
    .ok(c) {{ c.client_id }}
    .err(e) {{ "err:{{e}}" }}
  }}
  bad_str = match cmd_bad {{
    .ok(_) {{ "ok" }}
    .err(e) {{ e }}
  }}
  print("{{ok_str}}|{{bad_str}}")

  // 5: Program-supplied approve denies with access_denied
  denied_q = "response_type=code&client_id={{client.client_id}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp&state=deny"
  (a5, denied) = ask(take a4, .get, "/authorize", denied_q, [], "")
  print("{{denied.status}}|{{denied.body}}")

  // 6: Full PKCE S256 authorize -> 302 with code + state
  auth_q = "response_type=code&client_id={{client.client_id}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp&scope=notes%3Aread+notes%3Awrite&state=st42"
  (a6, auth_resp) = ask(take a5, .get, "/authorize", auth_q, [], "")
  code = extract_code(auth_resp.location)
  print("{{auth_resp.status}}|{{auth_resp.cache_control}}|{{code.size > 0}}")

  // 7: Token exchange -> 200 with access_token + refresh_token
  tok_body = "grant_type=authorization_code&code={{code}}&client_id={{client.client_id}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a7, tok_resp) = ask(take a6, .post, "/token", "", [], tok_body)
  tok = parse_token(tok_resp.body)
  print("{{tok_resp.status}}|{{tok_resp.cache_control}}|{{tok.token_type}}|{{tok.access_token.size > 0}}|{{tok.refresh_token.size > 0}}|{{tok.scope}}")

  // 8: Protected route GET /notes succeeds with Bearer access_token
  (a8, notes_ok) = ask(take a7, .get, "/notes", "", [("Authorization", "Bearer {{tok.access_token}}")], "")
  print("{{notes_ok.status}}|{{notes_ok.body}}")

  // 9: Protected route POST /notes with needs("notes:write") succeeds
  (a9, write_ok) = ask(take a8, .post, "/notes", "", [("Authorization", "Bearer {{tok.access_token}}")], "")
  print("{{write_ok.status}}|{{write_ok.body}}")

  // 10: Token bound to resource A is refused for resource B
  for_a = match verify_token(a9, tok.access_token, resource: "https://notes.example.com/mcp") {{
    .some(c) {{ c.subject }}
    .none {{ "none" }}
  }}
  for_b = match verify_token(a9, tok.access_token, resource: "https://other.example.com/mcp") {{
    .some(c) {{ c.subject }}
    .none {{ "none" }}
  }}
  print("{{for_a}}|{{for_b}}")

  // 11: Client registered via Client Metadata Document can also authorize
  cmd_q = "response_type=code&client_id=https%3A%2F%2Fclient.example.com%2Foauth.json&redirect_uri=http%3A%2F%2F127.0.0.1%3A9090%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp&scope=notes%3Aread"
  (a10, cmd_auth) = ask(take a9, .get, "/authorize", cmd_q, [], "")
  _ = a10
  cmd_code = extract_code(cmd_auth.location)
  print("{{cmd_auth.status}}|{{cmd_code.size > 0}}")
}}
"#,
        harness = auth_server_harness(),
    );

    let lines = run_printed(&source);
    assert_eq!(lines.len(), 12, "unexpected lines: {lines:#?}");
    assert_eq!(
        lines[0],
        r#"200|{"issuer":"https://auth.example.com","authorization_endpoint":"https://auth.example.com/authorize","token_endpoint":"https://auth.example.com/token","registration_endpoint":"https://auth.example.com/register","response_types_supported":["code"],"grant_types_supported":["authorization_code","refresh_token"],"code_challenge_methods_supported":["S256"],"token_endpoint_auth_methods_supported":["none"]}"#
    );
    assert_eq!(
        lines[1],
        r#"200|{"resource":"https://notes.example.com/mcp","authorization_servers":["https://auth.example.com"],"bearer_methods_supported":["header"]}"#
    );
    assert_eq!(lines[2], r#"400|{"error":"invalid_redirect_uri"}"#);
    assert_eq!(lines[3], "201|true|MCP CLI|none");
    assert_eq!(
        lines[4],
        "https://client.example.com/oauth.json|invalid_client_metadata"
    );
    assert_eq!(lines[5], r#"400|{"error":"access_denied"}"#);
    assert_eq!(lines[6], "302|no-store|true");
    assert_eq!(lines[7], "200|no-store|Bearer|true|true|notes:read notes:write");
    assert_eq!(lines[8], r#"200|"ana""#);
    assert_eq!(lines[9], r#"200|"wrote:ana""#);
    assert_eq!(lines[10], "ana|none");
    assert_eq!(lines[11], "302|true");
}

/// Refresh token rotation issues a fresh access + refresh token pair on each
/// use, and reusing a previously rotated refresh token ends the entire grant
/// (revoking both the active access token and the active refresh token).
fn oauth_refresh_token_rotation_and_reuse_revokes_grant() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let challenge = base64url_encode(&unhex(&sha256::hex(verifier.as_bytes())));

    let source = format!(
        r#"{harness}
fn approve_all(req: AuthRequest) -> Option[Approval] <Alloc> {{
  Option.some(Approval(subject: "bob", scopes: copy_scopes(req.scopes)))
}}

fn ask(
  auth: take AuthServer,
  method: Method,
  path: str,
  query: str,
  headers: take List[(str, str)],
  body: str,
) -> (AuthServer, Reply) <Time, Entropy, Alloc> {{
  req = Request(method: method, path: path, query: query, headers: headers, body: body)
  mut s = auth
  mut got = Reply(status: 500, location: "", cache_control: "", body: "")
  Http(
    request: {{ copy_req(req) }},
    send: fn(r) {{ got = to_reply(r) }},
    body: {{
      with routes()
      authorization_server(mut s, approve_all) {{
        get("/notes", my_notes)
      }}
      ()
    }},
  )
  (s, got)
}}

fn main() <Console, Alloc> {{
  with counting_entropy()
  with with_clock(instant(1700000000000))
  a0 = auth_server("https://auth.example.com", "https://notes.example.com/mcp")

  (a1, reg) = ask(take a0, .post, "/register", "", [], "\{{\"redirect_uris\":[\"http://127.0.0.1:8080/cb\"]\}}")
  cid = parse_client(reg.body).client_id

  auth_q = "response_type=code&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp&scope=notes%3Aread"
  (a2, auth_r) = ask(take a1, .get, "/authorize", auth_q, [], "")
  code = extract_code(auth_r.location)

  tok1_body = "grant_type=authorization_code&code={{code}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a3, tok1_r) = ask(take a2, .post, "/token", "", [], tok1_body)
  tok1 = parse_token(tok1_r.body)

  // 0: access_1 works
  (a4, r0) = ask(take a3, .get, "/notes", "", [("Authorization", "Bearer {{tok1.access_token}}")], "")
  print("{{r0.status}}|{{r0.body}}")

  // 1: rotate using refresh_1 -> fresh access_2 and refresh_2
  ref_body = "grant_type=refresh_token&refresh_token={{tok1.refresh_token}}&client_id={{cid}}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a5, ref_resp) = ask(take a4, .post, "/token", "", [], ref_body)
  tok2 = parse_token(ref_resp.body)
  print("{{ref_resp.status}}|{{tok2.access_token != tok1.access_token}}|{{tok2.refresh_token != tok1.refresh_token}}")

  // 2: old access_1 is retired (401), new access_2 works (200)
  (a6, r_old) = ask(take a5, .get, "/notes", "", [("Authorization", "Bearer {{tok1.access_token}}")], "")
  (a7, r_new) = ask(take a6, .get, "/notes", "", [("Authorization", "Bearer {{tok2.access_token}}")], "")
  print("{{r_old.status}}|{{r_new.status}}|{{r_new.body}}")

  // 3: REUSE of old refresh_1 -> 400 invalid_grant, ends the entire grant
  (a8, reuse) = ask(take a7, .post, "/token", "", [], ref_body)
  print("{{reuse.status}}|{{reuse.body}}")

  // 4: active access_2 is now revoked (401)
  (a9, after_access) = ask(take a8, .get, "/notes", "", [("Authorization", "Bearer {{tok2.access_token}}")], "")
  print("{{after_access.status}}")

  // 5: active refresh_2 is also revoked (400 invalid_grant)
  ref2_body = "grant_type=refresh_token&refresh_token={{tok2.refresh_token}}&client_id={{cid}}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a10, after_refresh) = ask(take a9, .post, "/token", "", [], ref2_body)
  _ = a10
  print("{{after_refresh.status}}|{{after_refresh.body}}")
}}
"#,
        harness = auth_server_harness(),
    );

    let lines = run_printed(&source);
    assert_eq!(
        lines,
        vec![
            r#"200|"bob""#,
            "200|true|true",
            r#"401|200|"bob""#,
            r#"400|{"error":"invalid_grant"}"#,
            "401",
            r#"400|{"error":"invalid_grant"}"#,
        ]
    );
}

/// Every rule violation returns the exact RFC 6749 error JSON and echoes
/// nothing it was sent: unregistered client/redirect_uri, missing or plain
/// PKCE, wrong code_verifier, code used twice, late/expired code, mismatched
/// resource on token or refresh, and unsupported grant_type.
fn oauth_rule_violations_return_rfc6749_errors_without_echoing() {
    let verifier = "dBjftJeZ4CVP-mB92K27uhbUJU1p1r_wW1gFWFOEjXk";
    let wrong_verifier = "AAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAAA";
    let challenge = base64url_encode(&unhex(&sha256::hex(verifier.as_bytes())));

    let source = format!(
        r#"{harness}
fn approve_all(req: AuthRequest) -> Option[Approval] <Alloc> {{
  Option.some(Approval(subject: "carol", scopes: copy_scopes(req.scopes)))
}}

fn ask(
  auth: take AuthServer,
  method: Method,
  path: str,
  query: str,
  headers: take List[(str, str)],
  body: str,
) -> (AuthServer, Reply) <Time, Entropy, Alloc> {{
  req = Request(method: method, path: path, query: query, headers: headers, body: body)
  mut s = auth
  mut got = Reply(status: 500, location: "", cache_control: "", body: "")
  Http(
    request: {{ copy_req(req) }},
    send: fn(r) {{ got = to_reply(r) }},
    body: {{
      with routes()
      authorization_server(mut s, approve_all) {{
        get("/notes", my_notes)
      }}
      ()
    }},
  )
  (s, got)
}}

fn main() <Console, Alloc> {{
  with counting_entropy()
  with with_clock(instant(1700000000000))
  a0 = auth_server("https://auth.example.com", "https://notes.example.com/mcp")

  (a1, reg) = ask(take a0, .post, "/register", "", [], "\{{\"redirect_uris\":[\"http://127.0.0.1:8080/cb\"]\}}")
  cid = parse_client(reg.body).client_id

  // 0: unregistered client_id
  (a2, e0) = ask(take a1, .get, "/authorize", "response_type=code&client_id=SECRET_UNKNOWN_CLIENT&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp", [], "")
  print("{{e0.status}}|{{e0.body}}")

  // 1: unregistered redirect_uri
  (a3, e1) = ask(take a2, .get, "/authorize", "response_type=code&client_id={{cid}}&redirect_uri=https%3A%2F%2Fevil.example.com%2Fsteal&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp", [], "")
  print("{{e1.status}}|{{e1.body}}")

  // 2: missing PKCE
  (a4, e2) = ask(take a3, .get, "/authorize", "response_type=code&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&resource=https%3A%2F%2Fnotes.example.com%2Fmcp", [], "")
  print("{{e2.status}}|{{e2.body}}")

  // 3: plain PKCE refused
  (a5, e3) = ask(take a4, .get, "/authorize", "response_type=code&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={verifier}&code_challenge_method=plain&resource=https%3A%2F%2Fnotes.example.com%2Fmcp", [], "")
  print("{{e3.status}}|{{e3.body}}")

  // 4: wrong code_verifier
  valid_q = "response_type=code&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_challenge={challenge}&code_challenge_method=S256&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a6, r_bad_pkce) = ask(take a5, .get, "/authorize", valid_q, [], "")
  code_bad_pkce = extract_code(r_bad_pkce.location)
  (a7, e4) = ask(take a6, .post, "/token", "", [], "grant_type=authorization_code&code={{code_bad_pkce}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={wrong_verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp")
  print("{{e4.status}}|{{e4.body}}")

  // 5: authorization code used twice -> invalid_grant AND revokes issued access token
  (a8, r_replay) = ask(take a7, .get, "/authorize", valid_q, [], "")
  code_replay = extract_code(r_replay.location)
  tok_q = "grant_type=authorization_code&code={{code_replay}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp"
  (a9, r_first_tok) = ask(take a8, .post, "/token", "", [], tok_q)
  first_tok = parse_token(r_first_tok.body)
  (a10, e5) = ask(take a9, .post, "/token", "", [], tok_q)
  (a11, revoked_check) = ask(take a10, .get, "/notes", "", [("Authorization", "Bearer {{first_tok.access_token}}")], "")
  print("{{e5.status}}|{{e5.body}}|{{revoked_check.status}}")

  // 6: expired / late code (advance clock past 300s TTL)
  (a12, r_late) = ask(take a11, .get, "/authorize", valid_q, [], "")
  code_late = extract_code(r_late.location)
  set_time(instant(1700000400000))
  (a13, e6) = ask(take a12, .post, "/token", "", [], "grant_type=authorization_code&code={{code_late}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp")
  print("{{e6.status}}|{{e6.body}}")

  // 7: mismatched resource on token exchange -> invalid_target
  (a14, r_res) = ask(take a13, .get, "/authorize", valid_q, [], "")
  code_res = extract_code(r_res.location)
  (a15, e7) = ask(take a14, .post, "/token", "", [], "grant_type=authorization_code&code={{code_res}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fother.example.com%2Fmcp")
  print("{{e7.status}}|{{e7.body}}")

  // 8: mismatched resource on refresh -> invalid_target
  (a16, r_ref) = ask(take a15, .get, "/authorize", valid_q, [], "")
  code_ref = extract_code(r_ref.location)
  (a17, r_good_tok) = ask(take a16, .post, "/token", "", [], "grant_type=authorization_code&code={{code_ref}}&client_id={{cid}}&redirect_uri=http%3A%2F%2F127.0.0.1%3A8080%2Fcb&code_verifier={verifier}&resource=https%3A%2F%2Fnotes.example.com%2Fmcp")
  good_tok = parse_token(r_good_tok.body)
  (a18, e8) = ask(take a17, .post, "/token", "", [], "grant_type=refresh_token&refresh_token={{good_tok.refresh_token}}&client_id={{cid}}&resource=https%3A%2F%2Fother.example.com%2Fmcp")
  print("{{e8.status}}|{{e8.body}}")

  // 9: unsupported grant_type -> unsupported_grant_type
  (a19, e9) = ask(take a18, .post, "/token", "", [], "grant_type=client_credentials&client_id={{cid}}")
  _ = a19
  print("{{e9.status}}|{{e9.body}}")
}}
"#,
        harness = auth_server_harness(),
    );

    let lines = run_printed(&source);
    assert_eq!(
        lines,
        vec![
            r#"400|{"error":"invalid_client"}"#,
            r#"400|{"error":"invalid_request"}"#,
            r#"400|{"error":"invalid_request"}"#,
            r#"400|{"error":"invalid_request"}"#,
            r#"400|{"error":"invalid_grant"}"#,
            r#"400|{"error":"invalid_grant"}|401"#,
            r#"400|{"error":"invalid_grant"}"#,
            r#"400|{"error":"invalid_target"}"#,
            r#"400|{"error":"invalid_target"}"#,
            r#"400|{"error":"unsupported_grant_type"}"#,
        ]
    );
    // Double-check no sentinel input or secret was echoed in any error response.
    for line in &lines {
        assert!(!line.contains("SECRET_UNKNOWN_CLIENT"));
        assert!(!line.contains("evil.example.com"));
        assert!(!line.contains(verifier));
        assert!(!line.contains(wrong_verifier));
        assert!(!line.contains("other.example.com"));
        assert!(!line.contains("client_credentials"));
    }
}

