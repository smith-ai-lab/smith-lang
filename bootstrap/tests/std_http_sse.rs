//! Tests for `std.http` Server-Sent Events (`Sse`, `SseEvent`, `SseStatus`,
//! `SseFrame`, `CapturedSse`, `format_sse_event`, `format_sse_comment`, `sse`,
//! `capture_sse`, and native chunked streaming in `listen`).

use std::io::{BufRead, BufReader, Read, Write};
use std::net::TcpStream;
use std::process::{Child, Command, Stdio};
use std::time::Duration;

use smith::target::Target;
use smith::{lower, scalar};

use crate::Test;
use crate::ports;
use crate::shared;
use crate::targets::{self, runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "http_sse_formatting_and_crlf_rejection",
        http_sse_formatting_and_crlf_rejection,
    ),
    (
        "http_sse_capture_disconnect_and_per_event_arena",
        http_sse_capture_disconnect_and_per_event_arena,
    ),
    (
        "http_sse_routes_dispatch_last_event_id_and_bearer",
        http_sse_routes_dispatch_last_event_id_and_bearer,
    ),
];

pub const MACHINE: &[Test] = &[
    (
        "http_sse_native_matches_evaluator",
        http_sse_native_matches_evaluator,
    ),
    (
        "http_sse_listen_streams_chunked_events_and_handles_disconnect",
        http_sse_listen_streams_chunked_events_and_handles_disconnect,
    ),
];

fn eval_stdout(source: &str) -> String {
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
    assert_eq!(
        outcome.status,
        0,
        "status={} stdout={}",
        outcome.status,
        String::from_utf8_lossy(&outcome.stdout),
    );
    String::from_utf8(outcome.stdout).expect("utf-8 stdout")
}

fn http_sse_formatting_and_crlf_rejection() {
    let source = r#"use std.console (Console, print)
use std.http (SseEvent, format_sse_comment, format_sse_event)

fn show(res: Result[str, str]) -> str <Alloc> {
  match res {
    .ok(s) { "ok:{s}" }
    .err(_why) { "err" }
  }
}

fn main() <Console, Alloc> {
  // Simple data-only event.
  e1 = SseEvent(event: .none, id: .none, data: "hello", retry_ms: .none)
  print("e1=[{show(format_sse_event(e1))}]")

  // Empty data still emits one empty data line.
  e2 = SseEvent(event: .none, id: .none, data: "", retry_ms: .none)
  print("e2=[{show(format_sse_event(e2))}]")

  // Full event with multi-line data (\n, \r\n, and lone \r).
  e3 = SseEvent(
    event: .some("update"),
    id: .some("42"),
    data: "line1\nline2\r\nline3\rline4",
    retry_ms: .some(3000),
  )
  print("e3=[{show(format_sse_event(e3))}]")

  // CR/LF rejection in event and id prevents frame injection.
  bad_ev_lf = SseEvent(event: .some("a\ndata: evil"), id: .none, data: "x", retry_ms: .none)
  bad_ev_cr = SseEvent(event: .some("a\rb"), id: .none, data: "x", retry_ms: .none)
  bad_id_lf = SseEvent(event: .none, id: .some("1\n2"), data: "x", retry_ms: .none)
  bad_id_cr = SseEvent(event: .none, id: .some("1\r\n2"), data: "x", retry_ms: .none)
  print("bad={show(format_sse_event(bad_ev_lf))},{show(format_sse_event(bad_ev_cr))},{show(format_sse_event(bad_id_lf))},{show(format_sse_event(bad_id_cr))}")

  // Comments (single-line, multi-line, empty).
  print("c1=[{format_sse_comment("ping")}]")
  print("c2=[{format_sse_comment("a\r\nb\nc")}]")
  print("c3=[{format_sse_comment("")}]")
}
"#;
    let expected = concat!(
        "e1=[ok:data: hello\n\n]\n",
        "e2=[ok:data: \n\n]\n",
        "e3=[ok:event: update\nid: 42\nretry: 3000\ndata: line1\ndata: line2\ndata: line3\ndata: line4\n\n]\n",
        "bad=err,err,err,err\n",
        "c1=[: ping\n\n]\n",
        "c2=[: a\n: b\n: c\n\n]\n",
        "c3=[: \n\n]\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn http_sse_capture_disconnect_and_per_event_arena() {
    let source = r#"use std.alloc (arena)
use std.console (Console, print)
use std.http (Sse, SseEvent, SseStatus, capture_sse, sse_comment, sse_send)
use std.int (saturating_add)

fn stream_with_arena() -> Nat <Sse, Alloc> {
  mut sent_count: Nat = 0
  loop i in 0..10 {
    st = arena {
      payload = "tick-{i}"
      sse_send(SseEvent(event: .some("tick"), id: .some("{i}"), data: payload, retry_ms: .none))
    }
    match st {
      .sent { sent_count = saturating_add(sent_count, 1) }
      .closed { break }
    }
  }
  sent_count
}

fn data_at(events: List[SseEvent], idx: Nat) -> str {
  if idx < events.size { events[idx].data } else { "" }
}

fn main() <Console, Alloc> {
  // Capture events + comments with no disconnect limit.
  c1 = capture_sse {
    _ = sse_comment("keepalive")
    _ = sse_send(SseEvent(event: .some("msg"), id: .some("1"), data: "hi", retry_ms: .none))
    "done"
  }
  print("c1:{c1.value}:{c1.events.size}:{c1.comments.size}:{c1.frames.size}:{c1.wire.size}:{c1.closed}")

  // Simulated disconnect after 3 events with per-event `arena { ... }`.
  c2 = capture_sse(close_after: .some(3)) {
    stream_with_arena()
  }
  print("c2:{c2.value}:{c2.events.size}:{c2.closed}:{data_at(c2.events, 0)},{data_at(c2.events, 1)},{data_at(c2.events, 2)}")

  // Immediate disconnect (`close_after: .some(0)`).
  c3 = capture_sse(close_after: .some(0)) {
    stream_with_arena()
  }
  print("c3:{c3.value}:{c3.events.size}:{c3.closed}")

  // Invalid CR/LF event closes stream without recording injected frame.
  c4 = capture_sse {
    s1 = sse_send(SseEvent(event: .some("bad\nevent"), id: .none, data: "x", retry_ms: .none))
    match s1 {
      .sent { "sent" }
      .closed { "closed" }
    }
  }
  print("c4:{c4.value}:{c4.events.size}:{c4.wire.size}:{c4.closed}")
}
"#;
    let expected = concat!(
        "c1:done:1:1:2:2:false\n",
        "c2:3:3:true:tick-0,tick-1,tick-2\n",
        "c3:0:0:true\n",
        "c4:closed:0:0:true\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn http_sse_routes_dispatch_last_event_id_and_bearer() {
    let source = r#"use std.console (Console, print)
use std.http (Caller, Http, Identity, Sse, SseEvent, bearer, body_text, caller, capture_sse, dispatch, get, routes, sse, sse_comment, sse_send, status)

fn health() -> str { "ok" }

fn events_stream(last_event_id: Option[str]) <Sse, Alloc> {
  from = last_event_id ?? "none"
  _ = sse_comment("hello")
  _ = sse_send(SseEvent(event: .some("resume"), id: .some("next"), data: "after:{from}", retry_ms: .some(1500)))
}

fn private_stream(last_event_id: Option[str]) <Sse, Identity, Alloc> {
  who = caller().subject
  from = last_event_id ?? "start"
  _ = sse_send(SseEvent(event: .some("private"), id: .none, data: "{who}:{from}", retry_ms: .none))
}

fn check(token: str) -> Option[Caller] <Alloc> {
  if token == "secret" {
    .some(Caller(subject: "ada", scopes: []))
  } else {
    .none
  }
}

fn first_data(events: List[SseEvent]) -> str {
  if events.size > 0 { events[0].data } else { "" }
}

fn app() <Http, Sse, Alloc> {
  with routes()
  get("/health", health)
  sse("/events", events_stream)
  with bearer(check)
  sse("/private/events", private_stream)
}

fn main() <Console, Alloc> {
  // 1: Sibling GET route works alongside sse routes.
  r1 = capture_sse {
    dispatch(.get, "/health") { app() }
  }
  print("r1:{status(r1.value)}:{body_text(r1.value)}:{r1.events.size}")

  // 2: GET /events without Last-Event-ID.
  r2 = capture_sse {
    dispatch(.get, "/events") { app() }
  }
  print("r2:{status(r2.value)}:{r2.comments.size}:{r2.events.size}:{first_data(r2.events)}")

  // 3: GET /events with mixed-case Last-Event-ID header.
  r3 = capture_sse {
    dispatch(.get, "/events", headers: [("Last-Event-ID", "77")]) { app() }
  }
  print("r3:{status(r3.value)}:{first_data(r3.events)}")

  // 4: POST /events returns 405 without running the SSE handler.
  r4 = capture_sse {
    dispatch(.post, "/events") { app() }
  }
  print("r4:{status(r4.value)}:{r4.events.size}:{r4.comments.size}")

  // 5: Guarded SSE route rejects unauthenticated request with 401.
  r5 = capture_sse {
    dispatch(.get, "/private/events") { app() }
  }
  print("r5:{status(r5.value)}:{r5.events.size}")

  // 6: Guarded SSE route runs with Caller and Last-Event-ID when authenticated.
  r6 = capture_sse {
    dispatch(.get, "/private/events", headers: [("Authorization", "Bearer secret"), ("last-event-id", "5")]) { app() }
  }
  print("r6:{status(r6.value)}:{first_data(r6.events)}")
}
"#;
    let expected = concat!(
        "r1:200:\"ok\":0\n",
        "r2:200:1:1:after:none\n",
        "r3:200:after:77\n",
        "r4:405:0:0\n",
        "r5:401:0\n",
        "r6:200:ada:5\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

const PARITY_PROGRAM: &str = r#"use std.alloc (arena)
use std.console (Console, print)
use std.http (Http, Sse, SseEvent, capture_sse, dispatch, format_sse_event, routes, sse, sse_comment, sse_send, status)

fn feed(last_id: Option[str]) <Sse, Alloc> {
  start = last_id ?? "0"
  _ = sse_comment("open")
  loop i in 0..5 {
    st = arena {
      sse_send(SseEvent(event: .some("item"), id: .some("{i}"), data: "{start}\nitem-{i}", retry_ms: .none))
    }
    match st {
      .sent { }
      .closed { break }
    }
  }
}

fn app() <Http, Sse, Alloc> {
  with routes()
  sse("/feed", feed)
}

fn main() <Console, Alloc> {
  cap = capture_sse(close_after: .some(3)) {
    dispatch(.get, "/feed", headers: [("Last-Event-ID", "9")]) { app() }
  }
  print("st={status(cap.value)} ev={cap.events.size} cm={cap.comments.size} cl={cap.closed}")
  loop w in cap.wire {
    print("[{w}]")
  }
  bad = format_sse_event(SseEvent(event: .some("x\ny"), id: .none, data: "z", retry_ms: .none))
  match bad {
    .ok(_) { print("bad=ok") }
    .err(_) { print("bad=err") }
  }
}
"#;

fn http_sse_native_matches_evaluator() {
    let program = lower(PARITY_PROGRAM.as_bytes()).unwrap_or_else(|e| panic!("{e:?}"));
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(PARITY_PROGRAM.as_bytes(), target, &outcome);
    }
}

const LISTEN_SSE_PROGRAM: &str = r#"use std.alloc (arena)
use std.deserialize (ReadError)
use std.http (Http, Sse, SseEvent, get, listen, routes, sse, sse_comment, sse_send)
use std.net (Net)
use std.text (from_text)

fn health() -> str { "ok" }

fn finite_stream(last_event_id: Option[str]) <Sse, Alloc> {
  from = last_event_id ?? "none"
  _ = sse_comment("keepalive")
  _ = sse_send(SseEvent(
    event: .some("hello"),
    id: .some("1"),
    data: "from:{from}\nline2",
    retry_ms: .some(2500),
  ))
  _ = sse_send(SseEvent(
    event: .none,
    id: .some("2"),
    data: "bye",
    retry_ms: .none,
  ))
}

fn loop_stream(_last_event_id: Option[str]) <Sse, Alloc> {
  loop i in 0..100000 {
    st = arena {
      sse_send(SseEvent(event: .some("tick"), id: .some("{i}"), data: "tick-{i}", retry_ms: .none))
    }
    match st {
      .sent { }
      .closed { break }
    }
  }
}

fn app() <Http, Sse, Alloc> {
  with routes()
  get("/health", health)
  sse("/events", finite_stream)
  sse("/loop", loop_stream)
}

fn main(args: List[str]) <Net, Alloc, Diverge> {
  if args.size == 0 { return }
  number: Result[1..65536, ReadError] = from_text("port", args[0])
  match number {
    .ok(port) {
      with listen(port: port)
      app()
    }
    .err(_e) { }
  }
}
"#;

fn listen_binary(target: Target) -> &'static [u8] {
    static X64: shared::Once<Vec<u8>> = shared::Once::new();
    static ARM64: shared::Once<Vec<u8>> = shared::Once::new();
    let cell = if target.name().ends_with("arm64") {
        &ARM64
    } else {
        &X64
    };
    cell.get(|| {
        targets::build(LISTEN_SSE_PROGRAM.as_bytes(), target).unwrap_or_else(|e| panic!("{e:?}"))
    })
}

struct Started {
    child: Child,
    port: u16,
}

impl Drop for Started {
    fn drop(&mut self) {
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

impl Started {
    fn new(target: Target) -> Started {
        let dir = crate::scratch::path("http_sse_listen");
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("server");
        crate::executable::write(&path, listen_binary(target));
        let server = ports::serve(ports::all(), |port| {
            let child = Command::new(&path)
                .arg(port.to_string())
                .stdout(Stdio::null())
                .stderr(Stdio::piped())
                .spawn()
                .unwrap();
            let mut s = Started { child, port };
            match s.wait_ready() {
                Ok(()) => ports::Start::Up(s),
                Err((_, said)) if said.contains("in use") => ports::Start::Taken,
                Err((status, said)) => {
                    ports::Start::Failed(format!("exited with {status}: {said:?}"))
                }
            }
        });
        std::fs::remove_dir_all(&dir).ok();
        server
    }

    fn wait_ready(&mut self) -> Result<(), (std::process::ExitStatus, String)> {
        let end = std::time::Instant::now() + Duration::from_secs(8);
        let mut probe: Option<TcpStream> = None;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                return Err((status, ports::said(&mut self.child)));
            }
            assert!(
                std::time::Instant::now() < end,
                "SSE server never became ready"
            );
            match &mut probe {
                None => {
                    if let Ok(mut stream) = TcpStream::connect(("127.0.0.1", self.port)) {
                        stream
                            .set_read_timeout(Some(Duration::from_millis(20)))
                            .unwrap();
                        let _ = stream.write_all(
                            b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n",
                        );
                        probe = Some(stream);
                    }
                }
                Some(stream) => match stream.read(&mut [0u8; 1]) {
                    Ok(0) => probe = None,
                    Ok(_) => return Ok(()),
                    Err(_) => {}
                },
            }
            std::thread::yield_now();
        }
    }
}

fn read_chunked_body(reader: &mut BufReader<TcpStream>) -> String {
    let mut out = Vec::new();
    loop {
        let mut line = String::new();
        reader.read_line(&mut line).unwrap();
        let trimmed = line.trim();
        let size = usize::from_str_radix(trimmed, 16)
            .unwrap_or_else(|e| panic!("invalid chunk size {trimmed:?}: {e}"));
        if size == 0 {
            let mut crlf = [0u8; 2];
            reader.read_exact(&mut crlf).unwrap();
            assert_eq!(&crlf, b"\r\n");
            break;
        }
        let mut buf = vec![0u8; size];
        reader.read_exact(&mut buf).unwrap();
        out.extend_from_slice(&buf);
        let mut crlf = [0u8; 2];
        reader.read_exact(&mut crlf).unwrap();
        assert_eq!(&crlf, b"\r\n");
    }
    String::from_utf8(out).unwrap()
}

fn http_sse_listen_streams_chunked_events_and_handles_disconnect() {
    let native_targets: Vec<Target> = targets::runnable()
        .into_iter()
        .filter(|t| t.name().starts_with("linux") || t.name().starts_with("macos"))
        .collect();
    for target in native_targets {
        targets::record(target, &[listen_binary(target)]);
        if targets::fingerprinting() {
            continue;
        }
        let server = Started::new(target);

        // 1. Stream finite SSE events with Last-Event-ID and verify headers + chunked body.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(
                    b"GET /events HTTP/1.1\r\nHost: localhost\r\nLast-Event-ID: 10\r\n\r\n",
                )
                .unwrap();
            let mut reader = BufReader::new(stream);
            let mut status_line = String::new();
            reader.read_line(&mut status_line).unwrap();
            assert_eq!(status_line, "HTTP/1.1 200 OK\r\n");

            let mut headers = Vec::new();
            loop {
                let mut line = String::new();
                reader.read_line(&mut line).unwrap();
                if line == "\r\n" {
                    break;
                }
                headers.push(line.to_ascii_lowercase());
            }
            assert!(
                headers.iter().any(|h| h == "content-type: text/event-stream\r\n"),
                "missing content-type header: {headers:?}"
            );
            assert!(
                headers.iter().any(|h| h == "cache-control: no-cache\r\n"),
                "missing cache-control header: {headers:?}"
            );
            assert!(
                headers.iter().any(|h| h == "transfer-encoding: chunked\r\n"),
                "missing transfer-encoding header: {headers:?}"
            );

            let body = read_chunked_body(&mut reader);
            let expected_body = concat!(
                ": keepalive\n\n",
                "event: hello\nid: 1\nretry: 2500\ndata: from:10\ndata: line2\n\n",
                "id: 2\ndata: bye\n\n",
            );
            assert_eq!(body, expected_body);
        }

        // 2. Connect to looping SSE endpoint, read headers + first chunk, then disconnect abruptly.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(b"GET /loop HTTP/1.1\r\nHost: localhost\r\n\r\n")
                .unwrap();
            let mut buf = [0u8; 256];
            let n = stream.read(&mut buf).unwrap();
            assert!(n > 0);
            // Drop stream abruptly to trigger `.closed` on the server.
        }

        // 3. Verify the server stayed healthy and serves a subsequent normal HTTP request.
        {
            let mut stream = TcpStream::connect(("127.0.0.1", server.port)).unwrap();
            stream
                .set_read_timeout(Some(Duration::from_secs(5)))
                .unwrap();
            stream
                .write_all(b"GET /health HTTP/1.1\r\nHost: localhost\r\nConnection: close\r\n\r\n")
                .unwrap();
            let mut resp = String::new();
            stream.read_to_string(&mut resp).unwrap();
            assert!(resp.starts_with("HTTP/1.1 200 OK\r\n"), "resp={resp:?}");
            assert!(resp.ends_with("\"ok\""), "resp={resp:?}");
        }
    }
}
