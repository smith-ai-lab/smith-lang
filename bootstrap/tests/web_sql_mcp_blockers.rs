//! Regression tests for compiler and stdlib blockers found while building `examples/`:
//! 1. Stateful handlers wrapping `std.mcp.stdio()` + `tool(f)` where `f` carries the handled effect.
//! 2. `std.http.listen` wrapping inner stateful handlers (`sql.open`, `routes`, `html.render`).
//! 3. `std/http.smith` having no unused imports under `smith check`.
//! 4. Cross-module `Describe` / `std.cli` preserving doc comments on structs and `pub` fields.

use smith::target::Target;
use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "stateful_handler_around_mcp_stdio_lowers_and_runs",
        stateful_handler_around_mcp_stdio_lowers_and_runs,
    ),
    (
        "listen_wrapping_stateful_sql_and_html_routes_compiles",
        listen_wrapping_stateful_sql_and_html_routes_compiles,
    ),
    (
        "std_http_has_no_unused_imports_on_project_check",
        std_http_has_no_unused_imports_on_project_check,
    ),
    (
        "cross_module_describe_preserves_struct_and_pub_field_doc_comments",
        cross_module_describe_preserves_struct_and_pub_field_doc_comments,
    ),
];

fn stateful_handler_around_mcp_stdio_lowers_and_runs() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.mcp (Messages, server, stdio, tool)

effect Store {
  fn next_id() -> u64
}

// Returns the next counter id.
fn bump(
  // Label echoed back.
  label: str,
) -> str <Store, Alloc> {
  id = next_id()
  "{label}:{id}"
}

fn serve() <Messages, Store, Alloc> {
  with server(name: "counter", version: "1")
  tool(bump)
}

fn main() <Console, Alloc> {
  mut n: u64 = 0
  mut sent = false
  mut reply = ""
  meta = "\"_meta\":\{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":\{\}\}"
  req = "\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/call\",\"params\":\{\"name\":\"bump\",\"arguments\":\{\"label\":\"ok\"\}, {meta}\}\}"
  Store(
    next_id: {
      n = wrapping_add(n, 1)
      n
    },
    body: {
      Console(
        print: fn(line, _end, to) {
          match to {
            .stdout { reply = line }
            .stderr { }
          }
        },
        input: fn(_prompt) {
          if sent {
            .none
          } else {
            sent = true
            .some(req)
          }
        },
        body: {
          with stdio()
          serve()
        },
      )
    },
  )
  print("{n}|{reply}")
}
"#;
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
    let stdout = String::from_utf8(outcome.stdout).expect("utf-8 stdout");
    assert!(stdout.starts_with("1|"), "expected counter 1, got: {stdout}");
    assert!(
        stdout.contains("ok:1"),
        "expected tool reply containing ok:1, got: {stdout}"
    );
}

fn listen_wrapping_stateful_sql_and_html_routes_compiles() {
    let source = r#"use std.fs (Fs)
use std.html (Html, body, h1, html, li, render, text, ul)
use std.http (BadRequest, Http, get, listen, post, routes)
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

fn list_notes() -> List[Note] <Sql, Alloc> {
  match sql.from(notes_table()) |> sql.all() {
    .ok(rows) { rows }
    .err(_e) { [] }
  }
}

fn create_note(new: NewNote) -> Result[Note, BadRequest] <Sql, Alloc> {
  existing = list_notes()
  mut next_id: Int = 1
  loop n in existing {
    if n.id >= next_id and n.id < 9223372036854775807 {
      next_id = n.id + 1
    }
  }
  note = Note(id: next_id, title: new.title)
  match sql.insert(notes_table(), note) {
    .ok(_) { .ok(note) }
    .err(_) { .err(BadRequest(message: "insert failed")) }
  }
}

fn notes_page() -> Html <Sql, Alloc> {
  all = list_notes()
  render() {
    html {
      body {
        h1 { text("Notes") }
        ul {
          loop n in all {
            li { text(n.title) }
          }
        }
      }
    }
  }
}

fn app() <Http, Sql, Alloc> {
  with routes()
  get("/", notes_page)
  get("/api/notes", list_notes)
  post("/api/notes", create_note)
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

fn std_http_has_no_unused_imports_on_project_check() {
    let dir = folder("http_check_clean");
    std::fs::write(
        dir.join("project.smith"),
        "use std.project (Package)\n\npackage = Package(name: \"app\")\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("main.smith"),
        "use std.http (get, listen, routes)\nuse std.net (Net)\n\nfn ping() -> str { \"ok\" }\n\nfn main() <Net, Alloc, Diverge> {\n  with listen(port: 8080)\n  with routes()\n  get(\"/ping\", ping)\n}\n",
    )
    .unwrap();
    let out = smith(&dir, &["check"]);
    assert!(
        out.status.success(),
        "smith check failed:\n{}",
        stderr(&out)
    );
}

fn cross_module_describe_preserves_struct_and_pub_field_doc_comments() {
    let dir = folder("cross_mod_cli_docs");
    std::fs::write(
        dir.join("project.smith"),
        "use std.project (Package)\n\npackage = Package(name: \"cli\")\n",
    )
    .unwrap();
    std::fs::write(
        dir.join("args.smith"),
        r#"use std.cli (Cli)

// Formats a greeting.
pub struct GreetArgs {
  // Person to greet.
  pub name: str
  // Repeat count.
  pub count: 1..100 = 1
}

pub fn usage() -> str <Alloc> {
  Cli[GreetArgs].help("greet")
}
"#,
    )
    .unwrap();
    std::fs::write(
        dir.join("main.smith"),
        "use args (usage)\nuse std.console (Console, print)\n\nfn main() <Console, Alloc> {\n  print(usage())\n}\n",
    )
    .unwrap();
    let out = smith(&dir, &["run", "main.smith"]);
    assert!(out.status.success(), "smith run failed:\n{}", stderr(&out));
    let stdout = String::from_utf8_lossy(&out.stdout);
    assert!(
        stdout.contains("Formats a greeting."),
        "missing struct doc comment:\n{stdout}"
    );
    assert!(
        stdout.contains("Person to greet."),
        "missing pub field doc comment:\n{stdout}"
    );
    assert!(
        stdout.contains("Repeat count."),
        "missing second pub field doc comment:\n{stdout}"
    );
}
