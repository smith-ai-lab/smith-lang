//! `std.http.at(path, body)` mounts a `Messages` server (such as `std.mcp.server`)
//! at a path inside `with routes()`, translating HTTP POST requests to
//! `Incoming` (with lowercased header names) and `Reply` to HTTP responses
//! (200 JSON, 202 empty, 4xx JSON), answering non-POST requests with 405, and
//! sharing outer effects (such as `Sql`) with sibling routes.

use smith::target::Target;
use smith::{lower, scalar};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "http_at_mounts_mcp_alongside_routes_and_shares_sql_state",
        http_at_mounts_mcp_alongside_routes_and_shares_sql_state,
    ),
    (
        "http_at_answers_any_messages_block_and_respects_earlier_routes",
        http_at_answers_any_messages_block_and_respects_earlier_routes,
    ),
    (
        "http_at_with_listen_and_sql_open_lowers_and_compiles",
        http_at_with_listen_and_sql_open_lowers_and_compiles,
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

fn http_at_mounts_mcp_alongside_routes_and_shares_sql_state() {
    let source = r#"use std.console (Console, print)
use std.http (BadRequest, Http, Request, Response, at, get, post, routes)
use std.list (freeze, push)
use std.mcp (server, tool)
use std.message (Method, content, content_type)
use std.sql
use std.sql (Sql)
use std.text (from_utf8)

struct Note {
  id: Int
  title: str
}

struct NewNote {
  title: str
}

fn notes_table() -> sql.Table[Note] {
  sql.table("notes")
}

fn health() -> str { "ok" }

// Lists all notes.
fn list_notes() -> List[Note] <Sql, Alloc> {
  match sql.from(notes_table()) |> sql.all() {
    .ok(rows) { rows }
    .err(_e) { [] }
  }
}

// Adds a new note with the given title.
fn add_note(
  // The title of the note.
  title: str,
) -> Result[Note, str] <Sql, Alloc> {
  existing = list_notes()
  mut next_id: Int = 1
  loop n in existing {
    if n.id >= next_id and n.id < 9223372036854775807 {
      next_id = n.id + 1
    }
  }
  note = Note(id: next_id, title: title)
  match sql.insert(notes_table(), note) {
    .ok(_) { .ok(note) }
    .err(_) { .err("insert failed") }
  }
}

fn create_note(new: NewNote) -> Result[Note, BadRequest] <Sql, Alloc> {
  match add_note(new.title) {
    .ok(n) { .ok(n) }
    .err(m) { .err(BadRequest(message: m)) }
  }
}

fn copy_req(r: Request) -> Request <Alloc> {
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {
    push(mut hs, r.headers[i])
  }
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}

fn resp_summary(r: Response) -> str <Alloc> {
  match r {
    .headers_only(h) { "{h.status}|none|" }
    .with_body(w) {
      ct = "{content_type(w.body)}"
      body = match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_e) { "" }
      }
      "{w.status}|{ct}|{body}"
    }
  }
}

fn app() <Http, Sql, Alloc> {
  with routes()
  get("/health", health)
  get("/notes", list_notes)
  post("/notes", create_note)
  at("/mcp") {
    with server(name: "notes", version: "1", origins: ["https://notes.example"])
    tool(add_note)
    tool(list_notes)
  }
}

fn ask(method: Method, path: str, headers: take List[(str, str)], body: str) <Sql, Console, Alloc> {
  req = Request(method: method, path: path, query: "", headers: headers, body: body)
  Http(
    request: { copy_req(req) },
    send: fn(r) { print(resp_summary(r)) },
    body: { app() },
  )
}

fn main() <Console, Alloc> {
  with sql.memory()
  meta = "\"_meta\":\{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":\{\}\}"
  bad_meta = "\"_meta\":\{\"io.modelcontextprotocol/protocolVersion\":\"2025-01-01\",\"io.modelcontextprotocol/clientCapabilities\":\{\}\}"

  // 0: sibling HTTP route
  ask(.get, "/health", [], "")
  // 1-2: non-POST to /mcp -> 405
  ask(.get, "/mcp", [], "")
  ask(.put, "/mcp", [], "")
  // 3: unmatched route -> 404
  ask(.get, "/missing", [], "")
  // 4: server/discover with mixed-case headers
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "server/discover")],
    "\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"server/discover\",\"params\":\{{meta}\}\}",
  )
  // 5: tools/list
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/list")],
    "\{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/list\",\"params\":\{{meta}\}\}",
  )
  // 6: HTTP POST /notes inserts note 1
  ask(.post, "/notes", [], "\{\"title\":\"via-http\"\}")
  // 7: MCP tools/call add_note inserts note 2
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "add_note")],
    "\{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":\{\"name\":\"add_note\",\"arguments\":\{\"title\":\"via-mcp\"\}, {meta}\}\}",
  )
  // 8: HTTP GET /notes sees both notes
  ask(.get, "/notes", [], "")
  // 9: MCP tools/call list_notes sees both notes
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/call"), ("Mcp-Name", "list_notes")],
    "\{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":\{\"name\":\"list_notes\",\"arguments\":\{\}, {meta}\}\}",
  )
  // 10: notification -> 202 with empty body
  ask(
    .post,
    "/mcp",
    [],
    "\{\"jsonrpc\":\"2.0\",\"method\":\"notifications/initialized\"\}",
  )
  // 11: disallowed Origin -> 403
  ask(
    .post,
    "/mcp",
    [("Origin", "https://evil.example"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "server/discover")],
    "\{\"jsonrpc\":\"2.0\",\"id\":5,\"method\":\"server/discover\",\"params\":\{{meta}\}\}",
  )
  // 12: allowed Origin -> 200
  ask(
    .post,
    "/mcp",
    [("Origin", "https://notes.example"), ("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "server/discover")],
    "\{\"jsonrpc\":\"2.0\",\"id\":6,\"method\":\"server/discover\",\"params\":\{{meta}\}\}",
  )
  // 13: unsupported protocol version -> 400
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2025-01-01"), ("Mcp-Method", "server/discover")],
    "\{\"jsonrpc\":\"2.0\",\"id\":7,\"method\":\"server/discover\",\"params\":\{{bad_meta}\}\}",
  )
  // 14: unknown method -> 404
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "unknown/method")],
    "\{\"jsonrpc\":\"2.0\",\"id\":8,\"method\":\"unknown/method\",\"params\":\{{meta}\}\}",
  )
  // 15: header mismatch -> 400
  ask(
    .post,
    "/mcp",
    [("MCP-Protocol-Version", "2026-07-28"), ("Mcp-Method", "tools/list")],
    "\{\"jsonrpc\":\"2.0\",\"id\":9,\"method\":\"server/discover\",\"params\":\{{meta}\}\}",
  )
}
"#;
    let lines = run_printed(source);
    assert_eq!(lines.len(), 16, "unexpected lines: {lines:#?}");
    assert_eq!(lines[0], "200|application/json|\"ok\"");
    assert_eq!(lines[1], "405|none|");
    assert_eq!(lines[2], "405|none|");
    assert_eq!(lines[3], "404|none|");

    assert!(lines[4].starts_with("200|application/json|"), "{}", lines[4]);
    assert!(lines[4].contains("\"supportedVersions\":[\"2026-07-28\"]"), "{}", lines[4]);
    assert!(lines[4].contains("\"tools\":{}"), "{}", lines[4]);

    assert!(lines[5].starts_with("200|application/json|"), "{}", lines[5]);
    assert!(lines[5].contains("\"name\":\"add_note\""), "{}", lines[5]);
    assert!(lines[5].contains("\"name\":\"list_notes\""), "{}", lines[5]);

    assert_eq!(lines[6], "200|application/json|{\"id\":1,\"title\":\"via-http\"}");

    assert!(lines[7].starts_with("200|application/json|"), "{}", lines[7]);
    assert!(lines[7].contains("\"structuredContent\":{\"id\":2,\"title\":\"via-mcp\"}"), "{}", lines[7]);

    assert_eq!(
        lines[8],
        "200|application/json|[{\"id\":1,\"title\":\"via-http\"},{\"id\":2,\"title\":\"via-mcp\"}]"
    );

    assert!(lines[9].starts_with("200|application/json|"), "{}", lines[9]);
    assert!(
        lines[9].contains("\"structuredContent\":[{\"id\":1,\"title\":\"via-http\"},{\"id\":2,\"title\":\"via-mcp\"}]"),
        "{}",
        lines[9]
    );

    assert_eq!(lines[10], "202|none|");

    assert!(lines[11].starts_with("403|application/json|"), "{}", lines[11]);
    assert!(lines[11].contains("-32600"), "{}", lines[11]);

    assert!(lines[12].starts_with("200|application/json|"), "{}", lines[12]);
    assert!(lines[12].contains("\"id\":6"), "{}", lines[12]);

    assert!(lines[13].starts_with("400|application/json|"), "{}", lines[13]);
    assert!(lines[13].contains("-32022"), "{}", lines[13]);

    assert!(lines[14].starts_with("404|application/json|"), "{}", lines[14]);
    assert!(lines[14].contains("-32601"), "{}", lines[14]);

    assert!(lines[15].starts_with("400|application/json|"), "{}", lines[15]);
    assert!(lines[15].contains("-32020"), "{}", lines[15]);
}

fn http_at_answers_any_messages_block_and_respects_earlier_routes() {
    let source = r#"use std.console (Console, print)
use std.http (Http, Request, Response, at, get, routes)
use std.list (freeze, push)
use std.mcp (Messages, Reply, answer, message)
use std.message (Method, content, content_type)
use std.text (from_utf8)

fn info() -> str { "custom-get" }

fn copy_req(r: Request) -> Request <Alloc> {
  mut hs: List[(str, str)] = []
  loop i in 0..r.headers.size {
    push(mut hs, r.headers[i])
  }
  Request(method: r.method, path: r.path, query: r.query, headers: hs, body: r.body)
}

fn resp_summary(r: Response) -> str <Alloc> {
  match r {
    .headers_only(h) { "{h.status}|none|" }
    .with_body(w) {
      ct = "{content_type(w.body)}"
      body = match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_e) { "" }
      }
      "{w.status}|{ct}|{body}"
    }
  }
}

fn app() <Http, Alloc> {
  with routes()
  get("/custom", info)
  at("/custom") {
    inc = message()
    if inc.text == "silent" {
      answer(.nothing)
    } else if inc.text == "deny" {
      answer(.refused((418, "\{\"denied\":true\}")))
    } else {
      mut first_name = ""
      if inc.headers.size > 0 {
        (n, _v) = inc.headers[0]
        first_name = n
      }
      answer(.answer("\{\"h\":\"{first_name}\",\"b\":\"{inc.text}\"\}"))
    }
  }
}

fn ask(method: Method, path: str, headers: take List[(str, str)], body: str) <Console, Alloc> {
  req = Request(method: method, path: path, query: "", headers: headers, body: body)
  Http(
    request: { copy_req(req) },
    send: fn(r) { print(resp_summary(r)) },
    body: { app() },
  )
}

fn main() <Console, Alloc> {
  ask(.get, "/custom", [], "")
  ask(.delete, "/custom", [], "")
  ask(.post, "/custom", [("X-Custom-Header", "1")], "hi")
  ask(.post, "/custom", [], "silent")
  ask(.post, "/custom", [], "deny")
}
"#;
    let lines = run_printed(source);
    assert_eq!(lines.len(), 5, "unexpected lines: {lines:#?}");
    assert_eq!(lines[0], "200|application/json|\"custom-get\"");
    assert_eq!(lines[1], "405|none|");
    assert_eq!(
        lines[2],
        "200|application/json|{\"h\":\"x-custom-header\",\"b\":\"hi\"}"
    );
    assert_eq!(lines[3], "202|none|");
    assert_eq!(lines[4], "418|application/json|{\"denied\":true}");
}

fn http_at_with_listen_and_sql_open_lowers_and_compiles() {
    let source = r#"use std.fs (Fs)
use std.http (BadRequest, Http, at, get, listen, post, routes)
use std.mcp (server, tool)
use std.net (Net)
use std.sql
use std.sql (Sql)

struct Note {
  id: Int
  title: str
}

struct NewNote {
  title: str
}

fn notes_table() -> sql.Table[Note] {
  sql.table("notes")
}

fn health() -> str { "ok" }

// Lists all notes.
fn list_notes() -> List[Note] <Sql, Alloc> {
  match sql.from(notes_table()) |> sql.all() {
    .ok(rows) { rows }
    .err(_e) { [] }
  }
}

// Adds a new note.
fn add_note(
  // Title of the note.
  title: str,
) -> Result[Note, str] <Sql, Alloc> {
  existing = list_notes()
  mut next_id: Int = 1
  loop n in existing {
    if n.id >= next_id and n.id < 9223372036854775807 {
      next_id = n.id + 1
    }
  }
  note = Note(id: next_id, title: title)
  match sql.insert(notes_table(), note) {
    .ok(_) { .ok(note) }
    .err(_) { .err("insert failed") }
  }
}

fn create_note(new: NewNote) -> Result[Note, BadRequest] <Sql, Alloc> {
  match add_note(new.title) {
    .ok(n) { .ok(n) }
    .err(m) { .err(BadRequest(message: m)) }
  }
}

fn app() <Http, Sql, Alloc> {
  with routes()
  get("/health", health)
  get("/notes", list_notes)
  post("/notes", create_note)
  at("/mcp") {
    with server(name: "notes", version: "1")
    tool(add_note)
    tool(list_notes)
  }
}

fn main() <Fs, Net, Alloc, Diverge> {
  with listen(port: 8080)
  _ = sql.open("notes.db") {
    app()
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    if let Err(m) = scalar::check(&program) {
        panic!(
            "scalar::check failed: {m:?} in fn `{}`",
            program.functions[m.function].name
        );
    }
    if let Some(target) = Target::host() {
        smith::compile(source.as_bytes(), target).unwrap_or_else(|e| {
            panic!(
                "compile failed:\n{}",
                smith::diag::render("test.smith", source.as_bytes(), &e)
            )
        });
    }
}
