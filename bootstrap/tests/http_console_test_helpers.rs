//! Tests for `std.http` (`body_text`, `dispatch`) and `std.console` (`scripted`, `capture`).

use smith::{lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "http_body_text_handles_headers_only_utf8_and_invalid_utf8",
        http_body_text_handles_headers_only_utf8_and_invalid_utf8,
    ),
    (
        "http_dispatch_handles_methods_params_query_headers_body_404_and_no_send",
        http_dispatch_handles_methods_params_query_headers_body_404_and_no_send,
    ),
    (
        "console_scripted_and_capture_record_streams_input_eof_and_value",
        console_scripted_and_capture_record_streams_input_eof_and_value,
    ),
];

pub const MACHINE: &[Test] = &[(
    "http_console_test_helpers_native_matches_evaluator",
    http_console_test_helpers_native_matches_evaluator,
)];

fn eval_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout)
    );
    String::from_utf8(outcome.stdout).expect("utf-8 stdout")
}

fn http_body_text_handles_headers_only_utf8_and_invalid_utf8() {
    let source = r#"use std.console (Console, print)
use std.http (HeadersOnly, Response, WithBody, body_text, status_of)
use std.message (bytes, header_value, json, text)

fn main() <Console, Alloc> {
  bare = Response.headers_only(HeadersOnly(status: 204, headers: []))
  print("bare:{status_of(bare)}:[{body_text(bare)}]")

  plain = Response.with_body(WithBody(status: 200, headers: [], body: text("hello world")))
  print("plain:{status_of(plain)}:[{body_text(plain)}]")

  empty = Response.with_body(WithBody(status: 200, headers: [], body: text("")))
  print("empty:{status_of(empty)}:[{body_text(empty)}]")

  js = Response.with_body(WithBody(status: 201, headers: [], body: json(42)))
  print("json:{status_of(js)}:[{body_text(js)}]")

  mut raw: List[Byte] = [65, 255, 66]
  invalid = Response.with_body(WithBody(status: 200, headers: [], body: bytes(raw, header_value("application/octet-stream"))))
  print("invalid:{status_of(invalid)}:[{body_text(invalid)}]")
}
"#;
    let expected = concat!(
        "bare:204:[]\n",
        "plain:200:[hello world]\n",
        "empty:200:[]\n",
        "json:201:[42]\n",
        "invalid:200:[]\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn http_dispatch_handles_methods_params_query_headers_body_404_and_no_send() {
    let source = r#"use std.console (Console, print)
use std.http (Caller, Http, Identity, Redirect, Text, bearer, body_text, caller, dispatch, get, post, routes, status_of)

struct Echo {
  msg: str
}

fn greet(id: u64, tag: str = "none") -> str <Alloc> {
  "{id}:{tag}"
}

fn echo(e: Echo) -> Echo {
  e
}

fn go_home() -> Redirect {
  Redirect(to: "/home")
}

fn whoami() -> Text <Identity> {
  Text(text: caller().subject)
}

fn check(token: str) -> Option[Caller] <Alloc> {
  if token == "ok" {
    .some(Caller(subject: "ada", scopes: []))
  } else {
    .none
  }
}

fn app() <Http, Alloc> {
  with routes()
  get("/items/:id", greet)
  post("/echo", echo)
  get("/redir", go_home)
  with bearer(check)
  get("/me", whoami)
}

fn main() <Console, Alloc> {
  r1 = dispatch(.get, "/items/7") { app() }
  print("r1:{status_of(r1)}:{body_text(r1)}")

  r2 = dispatch(.get, "/items/9", query: "tag=vip") { app() }
  print("r2:{status_of(r2)}:{body_text(r2)}")

  r3 = dispatch(.post, "/echo", body: "\{\"msg\":\"hi\"\}") { app() }
  print("r3:{status_of(r3)}:{body_text(r3)}")

  r4 = dispatch(.get, "/me") { app() }
  print("r4:{status_of(r4)}:{body_text(r4)}")

  r5 = dispatch(.get, "/me", headers: [("Authorization", "Bearer ok")]) { app() }
  print("r5:{status_of(r5)}:{body_text(r5)}")

  r6 = dispatch(.get, "/missing") { app() }
  print("r6:{status_of(r6)}:{body_text(r6)}")

  r7 = dispatch(.get, "/redir") { app() }
  st7 = status_of(r7)
  b7 = body_text(r7)
  hdr_count = match r7 {
    .headers_only(h) { h.headers.size }
    .with_body(w) { w.headers.size }
  }
  print("r7:{st7}:{hdr_count}:{b7}")

  // Block that never calls `send` yields 500 headers_only.
  r8 = dispatch(.get, "/silent") { }
  print("r8:{status_of(r8)}:{body_text(r8)}")
}
"#;
    let expected = concat!(
        "r1:200:\"7:none\"\n",
        "r2:200:\"9:vip\"\n",
        "r3:200:{\"msg\":\"hi\"}\n",
        "r4:401:\n",
        "r5:200:ada\n",
        "r6:404:\n",
        "r7:302:1:\n",
        "r8:500:\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn console_scripted_and_capture_record_streams_input_eof_and_value() {
    let source = r#"use std.console (Captured, Console, capture, input, print, scripted)
use std.list (get)

fn converse() -> u64 <Console, Alloc> {
  first = input("1> ") ?? "eof1"
  second = input("2> ") ?? "eof2"
  third = input("3> ") ?? "eof3"
  fourth = input("4> ") ?? "eof4"
  print("got:{first},{second}")
  print("after:{third},{fourth}", to: .stderr)
  print("done")
  42
}

fn run_with_scripted() -> Captured[Nat] <Alloc> {
  with scripted(["only"])
  a = input() ?? "none"
  b = input() ?? "none"
  print("{a}/{b}")
  a.size
}

fn main() <Console, Alloc> {
  s = scripted(["alpha", "beta"]) { converse() }
  print("val:{s.value}")
  print("out:{s.stdout.size}:{get(s.stdout, 0) ?? ""}|{get(s.stdout, 1) ?? ""}")
  print("err:{s.stderr.size}:{get(s.stderr, 0) ?? ""}")

  s2 = run_with_scripted()
  print("with:{s2.value}:{get(s2.stdout, 0) ?? ""}:{s2.stderr.size}")

  c = capture {
    line = input() ?? "empty"
    print("o:{line}")
    print("e:{line}", to: .stderr)
    99
  }
  print("cap:{c.value}:{get(c.stdout, 0) ?? ""}:{get(c.stderr, 0) ?? ""}")

  s3 = scripted(["x", "y"]) {
    first = input() ?? ""
    second = input() ?? ""
    print("pair:{first},{second}")
    items: List[str] = [first, second]
    items
  }
  print("noncopy_s:{s3.value.size}:{get(s3.value, 0) ?? ""}|{get(s3.value, 1) ?? ""}:{get(s3.stdout, 0) ?? ""}")

  c2 = capture {
    print("listed")
    items: List[str] = ["a", "b"]
    items
  }
  print("noncopy_c:{c2.value.size}:{get(c2.value, 0) ?? ""}|{get(c2.value, 1) ?? ""}:{get(c2.stdout, 0) ?? ""}")
}
"#;
    let expected = concat!(
        "val:42\n",
        "out:2:got:alpha,beta|done\n",
        "err:1:after:eof3,eof4\n",
        "with:4:only/none:0\n",
        "cap:99:o:empty:e:empty\n",
        "noncopy_s:2:x|y:pair:x,y\n",
        "noncopy_c:2:a|b:listed\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

const PARITY_PROGRAM: &str = r#"use std.console (Console, capture, input, print, scripted)
use std.http (Http, Text, body_text, dispatch, get, post, routes, status_of)
use std.list

struct Item {
  name: str
}

fn ping(q: str = "ok") -> Text <Alloc> {
  Text(text: "pong:{q}")
}

fn create(it: Item) -> Item {
  it
}

fn app() <Http, Alloc> {
  with routes()
  get("/ping", ping)
  post("/items", create)
}

fn main() <Console, Alloc> {
  r1 = dispatch(.get, "/ping", query: "q=yes") { app() }
  r2 = dispatch(.post, "/items", body: "\{\"name\":\"pen\"\}") { app() }
  r3 = dispatch(.get, "/nope") { app() }
  print("http:{status_of(r1)}:{body_text(r1)}|{status_of(r2)}:{body_text(r2)}|{status_of(r3)}:{body_text(r3)}")

  s = scripted(["one", "two"]) {
    a = input() ?? "-"
    b = input() ?? "-"
    c = input() ?? "-"
    print("{a}+{b}+{c}")
    print("warn", to: .stderr)
    7
  }
  print("scripted:{s.value}:{list.get(s.stdout, 0) ?? ""}:{list.get(s.stderr, 0) ?? ""}")

  cap = capture {
    print("hello")
    print("err", to: .stderr)
    3
  }
  print("capture:{cap.value}:{list.get(cap.stdout, 0) ?? ""}:{list.get(cap.stderr, 0) ?? ""}")
}
"#;

fn http_console_test_helpers_native_matches_evaluator() {
    let program = lower(PARITY_PROGRAM.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(PARITY_PROGRAM.as_bytes(), target, &outcome);
    }
}
