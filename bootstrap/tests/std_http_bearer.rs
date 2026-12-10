//! `std.http` guards routes with `bearer`, answers `Identity` (`caller()` ->
//! `Caller`) for guarded routes, refuses unguarded routes that carry
//! `Identity` at compile time, and allows user-written guards over `Routing`
//! and `Identity` with nothing of the library changed.

use smith::{check, lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "http_bearer_guards_routes_and_answers_identity",
        http_bearer_guards_routes_and_answers_identity,
    ),
    (
        "http_bearer_refuses_identity_route_before_guard",
        http_bearer_refuses_identity_route_before_guard,
    ),
    (
        "http_custom_guard_answers_identity_from_custom_header",
        http_custom_guard_answers_identity_from_custom_header,
    ),
];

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

fn http_bearer_guards_routes_and_answers_identity() {
    let source = r#"use std.console (Console, print)
use std.http (Caller, Http, Identity, Request, Response, bearer, caller, get, routes, status_of)
use std.int (saturating_add)
use std.list (freeze, push)
use std.message (Method, content)
use std.text (from_utf8)

struct Note {
  owner: str
  text: str
}

effect Store {
  fn notes_of(subject: str) -> List[Note]
  fn lookup(token: str) -> Option[Caller]
  fn note_hit()
  fn hits() -> Nat
}

fn test_store[T](body: fn() -> T <Store>) -> T <Alloc> {
  mut count: Nat = 0
  Store(
    notes_of: fn(subject) {
      if subject == "ana" {
        [Note(owner: "ana", text: "buy milk")]
      } else {
        []
      }
    },
    lookup: fn(token) {
      if token == "good-token" {
        Option.some(Caller(subject: "ana", scopes: ["notes:read"]))
      } else {
        Option.none
      }
    },
    note_hit: { count = saturating_add(count, 1) },
    hits: { count },
    body: body,
  )
}

fn check(token: str) -> Option[Caller] <Store> {
  lookup(token)
}

fn health() -> str { "ok" }

fn my_notes() -> List[Note] <Identity, Store> {
  note_hit()
  notes_of(caller().subject)
}

fn whoami() -> Caller <Identity> {
  caller()
}

fn copy_req(r: Request) -> Request <Alloc> {
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {
    push(mut hs, r.headers[i])
  }
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}

fn body_text(r: Response) -> str <Alloc> {
  match r {
    .headers_only(h) { "" }
    .with_body(w) {
      match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_e) { "" }
      }
    }
  }
}

fn app() <Http, Store, Alloc> {
  with routes()
  get("/health", health)
  with bearer(check)
  get("/notes", my_notes)
  get("/whoami", whoami)
}

fn ask(method: Method, path: str, headers: take List[(str, str)]) <Store, Console, Alloc> {
  req = Request(method: method, path: path, query: "", headers: headers, body: "")
  Http(
    request: { copy_req(req) },
    send: fn(r) { print("{status_of(r)}|{body_text(r)}|{hits()}") },
    body: { app() },
  )
}

fn main() <Console, Alloc> {
  with test_store()
  // 1. /health answers any request without auth
  ask(.get, "/health", [])
  // 2. /notes with no Authorization header -> 401, my_notes does not run (hits stays 0)
  ask(.get, "/notes", [])
  // 3. /notes with non-Bearer Authorization header -> 401, my_notes does not run
  ask(.get, "/notes", [("Authorization", "Basic dXNlcjpwYXNz")])
  // 4. /notes with empty Bearer token -> 401, my_notes does not run
  ask(.get, "/notes", [("Authorization", "Bearer ")])
  // 5. /notes with token refused by check -> 401, my_notes does not run
  ask(.get, "/notes", [("Authorization", "Bearer bad-token")])
  // 6. /unknown without auth -> 404 (not 401), my_notes does not run
  ask(.get, "/unknown", [])
  // 7. /notes with valid Bearer token -> 200 with caller's notes, hits becomes 1
  ask(.get, "/notes", [("Authorization", "Bearer good-token")])
  // 8. Case-insensitive Authorization header name -> 200 with Caller subject and scopes
  ask(.get, "/whoami", [("authorization", "Bearer good-token")])
}
"#;
    let lines = run_printed(source);
    assert_eq!(
        lines,
        vec![
            "200|\"ok\"|0",
            "401||0",
            "401||0",
            "401||0",
            "401||0",
            "404||0",
            "200|[{\"owner\":\"ana\",\"text\":\"buy milk\"}]|1",
            "200|{\"subject\":\"ana\",\"scopes\":[\"notes:read\"]}|1",
        ]
    );
}

fn http_bearer_refuses_identity_route_before_guard() {
    let source = r#"use std.http (Caller, Http, Identity, bearer, caller, get, routes)

struct Note {
  owner: str
}

fn check(token: str) -> Option[Caller] {
  Option.none
}

fn my_notes() -> List[Note] <Identity> {
  [Note(owner: caller().subject)]
}

fn main() <Http, Alloc> {
  with routes()
  get("/notes", my_notes)
  with bearer(check)
}
"#;
    let Err(errors) = check(source.as_bytes()) else {
        panic!("expected compile error when route needing Identity precedes bearer guard");
    };
    assert!(
        errors.iter().any(|e| e.message.contains("Identity")),
        "expected diagnostic mentioning Identity, got: {errors:?}"
    );
}

fn http_custom_guard_answers_identity_from_custom_header() {
    let source = r#"use std.console (Console, print)
use std.http (Caller, HeadersOnly, Http, Identity, Request, Response, Routing, answered, asked_of, caller, fits, fits_path, get, routes, status_of)
use std.int (saturating_add)
use std.list (freeze, push)
use std.message (Method, content)
use std.text (from_utf8)

effect Counter {
  fn bump()
  fn count() -> Nat
}

fn with_counter[T](body: fn() -> T <Counter>) -> T {
  mut n: Nat = 0
  Counter(
    bump: { n = saturating_add(n, 1) },
    count: { n },
    body: body,
  )
}

fn copy_caller(c: Caller) -> Caller <Alloc> {
  mut scopes: List[str] = []
  loop i in 0..c.scopes.size {
    push(mut scopes, c.scopes[i])
  }
  Caller(subject: c.subject, scopes: scopes)
}

fn find_key(headers: List[(str, str)]) -> Option[str] {
  mut found: Option[str] = Option.none
  loop i in 0..headers.size {
    (n, v) = headers[i]
    if n == "X-Api-Key" {
      match found {
        .some(_) { }
        .none { found = Option.some(v) }
      }
    }
  }
  found
}

fn api_key[T](check: fn(key: str) -> Option[Caller], body: fn() -> T <Routing, Identity>) -> T <Routing, Alloc> {
  allowed = match find_key(asked_of().headers) {
    .some(k) { check(k) }
    .none { Option.none }
  }
  match allowed {
    .some(c) {
      Identity(
        caller: { copy_caller(c) },
        body: body,
      )
    }
    .none {
      Routing(
        fits: fn(method, path) {
          match fits(method, path) {
            .some(parts) {
              answered(Response.headers_only(HeadersOnly(status: 401, headers: [])))
              Option.none
            }
            .none { Option.none }
          }
        },
        fits_path: fn(path) {
          if fits_path(path) {
            answered(Response.headers_only(HeadersOnly(status: 401, headers: [])))
          }
          false
        },
        asked_of: { asked_of() },
        answered: fn(r) { answered(r) },
        body: {
          Identity(
            caller: { Caller(subject: "", scopes: []) },
            body: body,
          )
        },
      )
    }
  }
}

fn check_key(key: str) -> Option[Caller] <Alloc> {
  if key == "secret-42" {
    Option.some(Caller(subject: "svc-bot", scopes: ["read"]))
  } else {
    Option.none
  }
}

fn health() -> str { "ok" }

fn secret() -> str <Identity, Counter> {
  bump()
  caller().subject
}

fn copy_req(r: Request) -> Request <Alloc> {
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {
    push(mut hs, r.headers[i])
  }
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}

fn body_text(r: Response) -> str <Alloc> {
  match r {
    .headers_only(h) { "" }
    .with_body(w) {
      match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_e) { "" }
      }
    }
  }
}

fn app() <Http, Counter, Alloc> {
  with routes()
  get("/health", health)
  with api_key(check_key)
  get("/secret", secret)
}

fn ask(path: str, headers: take List[(str, str)]) <Counter, Console, Alloc> {
  req = Request(method: .get, path: path, query: "", headers: headers, body: "")
  Http(
    request: { copy_req(req) },
    send: fn(r) { print("{status_of(r)}|{body_text(r)}|{count()}") },
    body: { app() },
  )
}

fn main() <Console, Alloc> {
  with with_counter()
  ask("/health", [])
  ask("/secret", [])
  ask("/secret", [("X-Api-Key", "wrong")])
  ask("/secret", [("X-Api-Key", "secret-42")])
}
"#;
    let lines = run_printed(source);
    assert_eq!(
        lines,
        vec![
            "200|\"ok\"|0",
            "401||0",
            "401||0",
            "200|\"svc-bot\"|1",
        ]
    );
}
