//! `smith new`: scaffolds a new Smith project directory.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use crate::{USAGE, flag_of_smith, text};

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Template {
    Default,
    Web,
    Mcp,
    Native,
    Cli,
    Ml,
    Os,
}

impl Template {
    fn from_flag(flag: &str) -> Option<Self> {
        match flag {
            "--web" => Some(Self::Web),
            "--mcp" => Some(Self::Mcp),
            "--native" => Some(Self::Native),
            "--cli" => Some(Self::Cli),
            "--ml" => Some(Self::Ml),
            "--os" => Some(Self::Os),
            _ => None,
        }
    }

    fn flag_name(self) -> &'static str {
        match self {
            Self::Default => "",
            Self::Web => "--web",
            Self::Mcp => "--mcp",
            Self::Native => "--native",
            Self::Cli => "--cli",
            Self::Ml => "--ml",
            Self::Os => "--os",
        }
    }
}

pub fn run(args: &[OsString]) -> Result<ExitCode, String> {
    let mut template: Option<Template> = None;
    let mut dir: Option<PathBuf> = None;

    for arg in args {
        let arg = text(arg)?;
        if arg == "--timings" || arg == "--watch" {
            return Err(flag_of_smith(arg, "new"));
        } else if let Some(chosen) = Template::from_flag(arg) {
            if let Some(prev) = template {
                if prev == chosen {
                    return Err(format!("`{arg}` is given twice"));
                }
                return Err(format!(
                    "conflicting template flags `{}` and `{arg}`; choose at most one of --web, --mcp, --native, --cli, --ml, --os",
                    prev.flag_name()
                ));
            }
            template = Some(chosen);
        } else if arg.starts_with('-') {
            return Err(format!(
                "unknown flag `{arg}`; the flags of `smith new` are --web, --mcp, --native, --cli, --ml, and --os\n{USAGE}"
            ));
        } else if dir.is_some() {
            return Err(format!("`smith new` takes one directory\n{USAGE}"));
        } else if arg.is_empty() {
            return Err(format!("`smith new` needs a directory name\n{USAGE}"));
        } else {
            dir = Some(PathBuf::from(arg));
        }
    }

    let Some(dir) = dir else {
        return Err(format!("`smith new` needs a directory name\n{USAGE}"));
    };
    let template = template.unwrap_or(Template::Default);
    let name = package_name(&dir)?;

    prepare_dir(&dir)?;

    for (filename, content) in files_for(template, &name) {
        write_file(&dir.join(filename), &content)?;
    }

    Ok(ExitCode::SUCCESS)
}

/// Derives a valid Smith package name from the target directory path.
fn package_name(dir: &Path) -> Result<String, String> {
    let raw = match dir.file_name() {
        Some(name) => Some(name.to_os_string()),
        None => {
            let resolved = std::env::current_dir().ok().map(|cwd| cwd.join(dir));
            resolved
                .as_deref()
                .and_then(|p| p.canonicalize().ok())
                .and_then(|p| p.file_name().map(|n| n.to_os_string()))
        }
    };
    let Some(raw) = raw else {
        return Err(format!(
            "cannot derive a package name from `{}`",
            dir.display()
        ));
    };
    let raw = raw.to_string_lossy();
    let mut cleaned = String::with_capacity(raw.len());
    let mut prev_dash = false;
    for ch in raw.chars() {
        if ch.is_ascii_alphanumeric() || ch == '_' || ch == '-' {
            cleaned.push(ch);
            prev_dash = ch == '-';
        } else if !prev_dash && !cleaned.is_empty() {
            cleaned.push('-');
            prev_dash = true;
        }
    }
    let cleaned = cleaned.trim_matches('-').to_string();
    if cleaned.is_empty() {
        return Err(format!(
            "cannot derive a package name from `{}`",
            dir.display()
        ));
    }
    Ok(cleaned)
}

/// Ensures `dir` either does not exist yet (creating it) or is an empty directory.
fn prepare_dir(dir: &Path) -> Result<(), String> {
    if dir.as_os_str().is_empty() {
        return Err("directory name must not be empty".to_string());
    }
    if dir.exists() {
        if !dir.is_dir() {
            return Err(format!("{}: exists and is not a directory", dir.display()));
        }
        let mut entries = std::fs::read_dir(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        if entries.next().is_some() {
            return Err(format!("{}: directory is not empty", dir.display()));
        }
        Ok(())
    } else {
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))
    }
}

fn write_file(path: &Path, content: &str) -> Result<(), String> {
    std::fs::write(path, content).map_err(|e| format!("{}: {e}", path.display()))
}

fn files_for(template: Template, name: &str) -> Vec<(&'static str, String)> {
    match template {
        Template::Default => default_files(name),
        Template::Web => web_files(name),
        Template::Mcp => mcp_files(name),
        Template::Native => native_files(name),
        Template::Cli => cli_files(name),
        Template::Ml => ml_files(name),
        Template::Os => os_files(name),
    }
}

fn default_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use std.project (Package)

package = Package(name: "{name}")
"#
    );
    let main = r#"use std.console (Console, print)

pub fn greeting() -> str { "hello world" }

fn main() <Console> {
  print(greeting())
}
"#
    .to_string();
    let test = r#"use main (greeting)
use std.test (Failed, expect)

fn test_greeting() -> Result[(), Failed] {
  expect { greeting() == "hello world" }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn web_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use main (app)
use std.fs (Fs)
use std.http (listen)
use std.net (Net)
use std.project (Package)
use std.sql

package = Package(name: "{name}")

pub fn serve(port: 1..65536 = 8080) <Fs, Net, Alloc, Diverge> {{
  with listen(port: port)
  _ = sql.open("notes.db") {{
    app()
  }}
}}
"#
    );
    let main = format!(
        r#"use std.fs (Fs)
use std.html (Html, a, article, body, h1, h2, head, html, li, link, p, render, text, title, ul)
use std.http (BadRequest, Http, NotFound, at, get, listen, post, routes)
use std.mcp (mcp, tool)
use std.net (Net)
use std.sql
use std.sql (Sql)

// A note stored in SQL and exposed over HTML, JSON, and MCP.
pub struct Note {{
  // Unique identifier of the note.
  pub id: Int
  // Short title of the note.
  pub title: str
  // Body text of the note.
  pub body: str
}}

// Payload for creating a new note over JSON.
pub struct NewNote {{
  // Short title of the note.
  pub title: str
  // Body text of the note.
  pub body: str
}}

pub fn notes_table() -> sql.Table[Note] {{
  sql.table("notes")
}}

// Lists every stored note in ascending id order.
pub fn list_notes() -> List[Note] <Sql, Alloc> {{
  res = sql.from(notes_table())
    |> sql.order_by(.asc) {{ n -> n.id }}
    |> sql.all()
  match res {{
    .ok(rows) {{ rows }}
    .err(_e) {{ [] }}
  }}
}}

// Fetches a single note by its numeric id.
pub fn get_note(
  // The numeric id of the note.
  id: Int,
) -> Result[Note, NotFound] <Sql, Alloc> {{
  res = sql.from(notes_table())
    |> sql.where {{ n -> n.id == id }}
    |> sql.one()
  match res {{
    .ok(note) {{ .ok(note) }}
    .err(_e) {{ .err(NotFound(message: "note {{id}} not found")) }}
  }}
}}

// Creates and persists a new note.
pub fn add_note(
  // Short title of the note.
  title: str,
  // Body text of the note.
  body: str,
) -> Result[Note, BadRequest] <Sql, Alloc> {{
  if title.size == 0 {{
    return .err(BadRequest(message: "title must not be empty"))
  }}
  existing = list_notes()
  mut next_id: Int = 1
  loop n in existing {{
    if n.id >= next_id and n.id < 9223372036854775807 {{
      next_id = n.id + 1
    }}
  }}
  note = Note(id: next_id, title: title, body: body)
  match sql.insert(notes_table(), note) {{
    .ok(_count) {{ .ok(note) }}
    .err(_e) {{ .err(BadRequest(message: "failed to store note")) }}
  }}
}}

pub fn create_note(new: NewNote) -> Result[Note, BadRequest] <Sql, Alloc> {{
  add_note(new.title, new.body)
}}

pub fn notes_page() -> Html <Sql, Alloc> {{
  all = list_notes()
  render() {{
    html {{
      head {{
        title {{ text("Smith Notes") }}
      }}
      body {{
        h1 {{ text("Smith Notes") }}
        p {{
          text("JSON API: ")
          a(href: link("/api/notes")) {{ text("/api/notes") }}
        }}
        ul {{
          loop note in all {{
            li {{
              article {{
                h2 {{ text(note.title) }}
                p {{ text(note.body) }}
              }}
            }}
          }}
        }}
      }}
    }}
  }}
}}

pub fn app() <Http, Sql, Alloc> {{
  with routes()
  get("/", notes_page)
  get("/api/notes", list_notes)
  get("/api/notes/:id", get_note)
  post("/api/notes", create_note)
  at("/mcp") {{
    with mcp(name: "{name}", version: "1", instructions: .some("Manage notes stored in SQL."))
    tool(list_notes)
    tool(get_note)
    tool(add_note)
  }}
}}

fn main() <Fs, Net, Alloc, Diverge> {{
  with listen(port: 8080)
  _ = sql.open("notes.db") {{
    app()
  }}
}}
"#
    );
    let test = r#"use main (Note, app)
use std.deserialize (ReadError)
use std.http (Http, Request, Response, status_of)
use std.json (from_json)
use std.list (freeze)
use std.message (Method, content)
use std.sql
use std.sql (Sql)
use std.test (Failed, expect)
use std.text (contains, from_utf8)

fn body_of(r: Response) -> str <Alloc> {
  match r {
    .headers_only(_h) { "" }
    .with_body(w) {
      match from_utf8(freeze(content(w.body))) {
        .ok(t) { t }
        .err(_e) { "" }
      }
    }
  }
}

fn send_req(method: Method, path: str, body: str) -> (100..600, str) <Sql, Alloc> {
  mut status: 100..600 = 500
  mut resp = ""
  Http(
    request: { Request(method: method, path: path, query: "", headers: [], body: body) },
    send: fn(r) {
      status = status_of(r)
      resp = body_of(r)
    },
    body: { app() },
  )
  (status, resp)
}

fn test_web_html_json_sql_and_mcp() -> Result[(), Failed] <Alloc> {
  sql.memory {
    // 1. Create a note via JSON POST /api/notes
    (create_status, create_body) = send_req(.post, "/api/notes", "\{\"title\":\"Hello\",\"body\":\"From Smith <3\"\}")
    try expect { create_status == 200 }
    parsed: Result[Note, ReadError] = from_json(create_body)
    created = match parsed {
      .ok(n) { n }
      .err(_e) { Note(id: 0, title: "", body: "") }
    }
    try expect { created.id == 1 }
    try expect { created.title == "Hello" }

    // 2. Fetch the note via JSON GET /api/notes/1
    (get_status, get_body) = send_req(.get, "/api/notes/1", "")
    try expect { get_status == 200 }
    try expect { contains(get_body, "\"title\":\"Hello\"") }

    // 3. Missing note returns 404
    (miss_status, _miss_body) = send_req(.get, "/api/notes/99", "")
    try expect { miss_status == 404 }

    // 4. HTML page renders and escapes note content
    (html_status, html_body) = send_req(.get, "/", "")
    try expect { html_status == 200 }
    try expect { contains(html_body, "<h1>Smith Notes</h1>") }
    try expect { contains(html_body, "From Smith &lt;3") }

    // 5. MCP tools/list exposes the SQL-backed tools
    meta = "\"_meta\":\{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":\{\}\}"
    (list_status, list_body) = send_req(
      .post,
      "/mcp",
      "\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":\{{meta}\}\}",
    )
    try expect { list_status == 200 }
    try expect { contains(list_body, "\"name\":\"add_note\"") }
    try expect { contains(list_body, "\"name\":\"list_notes\"") }

    // 6. MCP tools/call creates a second note visible to HTTP JSON API
    (call_status, call_body) = send_req(
      .post,
      "/mcp",
      "\{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":\{\"name\":\"add_note\",\"arguments\":\{\"title\":\"MCP Note\",\"body\":\"Created via MCP\"\}, {meta}\}\}",
    )
    try expect { call_status == 200 }
    try expect { contains(call_body, "MCP Note") }

    (all_status, all_body) = send_req(.get, "/api/notes", "")
    try expect { all_status == 200 }
    try expect { contains(all_body, "Hello") }
    expect { contains(all_body, "MCP Note") }
  }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn mcp_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use main (serve)
use std.console (Console)
use std.mcp (stdio)
use std.project (Package)

package = Package(name: "{name}")

pub fn local() <Console, Alloc> {{
  with stdio()
  serve()
}}
"#
    );
    let main = format!(
        r#"use std.console (Console)
use std.mcp (Messages, mcp, stdio, tool)

// Adds two whole numbers.
pub fn add(
  // The first number.
  a: Int,
  // The second number.
  b: Int,
) -> Result[Int, str] {{
  sum = a + b
  if sum < -9223372036854775808 or sum > 9223372036854775807 {{
    .err("the sum does not fit")
  }} else {{
    .ok(sum)
  }}
}}

// Divides one whole number by another.
pub fn divide(
  // The number that is divided.
  a: Int,
  // The number it is divided by.
  b: Int,
) -> Result[Int, str] {{
  if b == 0 {{
    .err("b is zero")
  }} else if a == -9223372036854775808 and b == -1 {{
    .err("the quotient does not fit")
  }} else {{
    .ok(a / b)
  }}
}}

pub fn serve() <Messages, Alloc> {{
  with mcp(name: "{name}", version: "1")
  tool(add)
  tool(divide)
}}

fn main() <Console, Alloc> {{
  with stdio()
  serve()
}}
"#
    );
    let test = r#"use main (serve)
use std.console (Console)
use std.mcp (stdio)
use std.test (Failed, expect)
use std.text (contains)

fn send_mcp(payload: str) -> str <Alloc> {
  mut sent = false
  mut reply = ""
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
        .some(payload)
      }
    },
    body: {
      with stdio()
      serve()
    },
  )
  reply
}

fn test_mcp_tools_list_and_call() -> Result[(), Failed] <Alloc> {
  meta = "\"_meta\":\{\"io.modelcontextprotocol/protocolVersion\":\"2026-07-28\",\"io.modelcontextprotocol/clientCapabilities\":\{\}\}"

  listed = send_mcp("\{\"jsonrpc\":\"2.0\",\"id\":1,\"method\":\"tools/list\",\"params\":\{{meta}\}\}")
  try expect { contains(listed, "\"name\":\"add\"") }
  try expect { contains(listed, "\"name\":\"divide\"") }

  sum_reply = send_mcp("\{\"jsonrpc\":\"2.0\",\"id\":2,\"method\":\"tools/call\",\"params\":\{\"name\":\"add\",\"arguments\":\{\"a\":4,\"b\":5\}, {meta}\}\}")
  try expect { contains(sum_reply, "9") }

  div_reply = send_mcp("\{\"jsonrpc\":\"2.0\",\"id\":3,\"method\":\"tools/call\",\"params\":\{\"name\":\"divide\",\"arguments\":\{\"a\":6,\"b\":3\}, {meta}\}\}")
  try expect { contains(div_reply, "2") }

  err_reply = send_mcp("\{\"jsonrpc\":\"2.0\",\"id\":4,\"method\":\"tools/call\",\"params\":\{\"name\":\"divide\",\"arguments\":\{\"a\":6,\"b\":0\}, {meta}\}\}")
  try expect { contains(err_reply, "b is zero") }
  expect { contains(err_reply, "\"isError\":true") }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn native_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use std.project (Package)

package = Package(name: "{name}")
"#
    );
    let main = r#"use std.gpu (Frame, Vec2, Vec3, Vec4, vec2, vec3, vec4)
use std.gpu
use std.window (Win, Window)
use std.window

pub struct Vertex {
  pub pos: Vec2
  pub color: Vec3
}

pub struct Uniforms {
  pub scale: f32
}

pub struct Inter {
  pub color: Vec3
}

pub fn run_triangle() <Window, Gpu, Diverge> {
  verts: [3]Vertex = [
    Vertex(pos: vec2(0.0, 0.5), color: vec3(1.0, 0.2, 0.2)),
    Vertex(pos: vec2(-0.5, -0.5), color: vec3(0.2, 1.0, 0.2)),
    Vertex(pos: vec2(0.5, -0.5), color: vec3(0.2, 0.4, 1.0)),
  ]
  tri = gpu.mesh(verts)
  pipe = gpu.pipeline(
    vertex: fn(v: Vertex, u: Uniforms) -> (Vec4, Inter) {
      scaled = v.pos * u.scale
      pos_args: (Vec2, f32, f32) = (scaled, 0.0, 1.0)
      clip: Vec4 = Convert.convert(pos_args)
      (clip, Inter(color: v.color.rgb))
    },
    fragment: fn(inter: Inter, _u: Uniforms) -> Vec4 {
      rgba_args: (Vec3, f32) = (inter.color.rgb, 1.0)
      rgba: Vec4 = Convert.convert(rgba_args)
      rgba
    },
  )
  window.open("Smith Triangle", 800, 600) { win: mut Win ->
    loop {
      ev = window.next_event(mut win)
      match ev {
        .close { break }
        .key_down(.escape) { break }
        .redraw {
          window.render(mut win) { frame: mut Frame ->
            gpu.clear(mut frame, vec4(0.05, 0.05, 0.08, 1.0))
            gpu.draw(mut frame, pipe, tri, Uniforms(scale: 1.0))
          }
        }
        _ {}
      }
    }
  }
}

fn main() <Window, Gpu, Diverge> {
  run_triangle()
}
"#
    .to_string();
    let test = r#"use main (run_triangle)
use std.int (wrapping_add)
use std.test (Failed, expect)
use std.window (Event, Win, Window)
use std.window

fn test_redraw_renders_and_escape_closes() -> Result[(), Failed] <Gpu, Diverge> {
  mut opened = false
  mut closed = false
  mut step: u64 = 0
  mut rendered: u64 = 0

  Window(
    create: fn(_title, _w, _h) {
      opened = true
      window.handle(1)
    },
    close: fn(_win) {
      closed = true
    },
    next_event: fn(_win: mut Win) -> Event {
      s = step
      step = wrapping_add(s, 1)
      match s {
        0 { Event.redraw }
        1 { Event.redraw }
        _ { Event.key_down(.escape) }
      }
    },
    request_redraw: fn(_win: mut Win) { },
    render: fn(_win: mut Win, _draw) {
      rendered = wrapping_add(rendered, 1)
    },
    body: { run_triangle() },
  )

  try expect { opened }
  try expect { rendered == 2 }
  expect { closed }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn cli_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use std.project (Package)

package = Package(name: "{name}")
"#
    );
    let main = format!(
        r#"use std.cli
use std.cli (CliError)
use std.console (Console, print)

// Formats and repeats a greeting message.
pub struct GreetArgs {{
  // Person or group to greet.
  pub name: str
  // Greeting prefix.
  pub greeting: str = "Hello"
  // Number of times to repeat the greeting.
  pub count: 1..100 = 1
  // Emit uppercase emphasis.
  pub loud: bool = false
}}

pub fn parse_args(args: Slice[str]) -> Result[GreetArgs, CliError] <Alloc> {{
  cli.parse(args, program: "{name}")
}}

pub fn run_cli(args: Slice[str]) -> str <Alloc> {{
  match parse_args(args) {{
    .ok(cfg) {{
      punct = if cfg.loud {{ "!" }} else {{ "." }}
      "{{cfg.greeting}}, {{cfg.name}}{{punct}} (x{{cfg.count}})"
    }}
    .err(.help(text)) {{ text }}
    .err(e) {{ "error: {{e}}" }}
  }}
}}

fn main() <Console, Alloc> {{
  print(run_cli(["--name", "Smith", "--count=3", "--loud"]))
}}
"#
    );
    let test = format!(
        r#"use main (GreetArgs, parse_args, run_cli)
use std.cli (Cli)
use std.test (Failed, expect)
use std.text (contains)

fn test_parse_defaults_and_flags() -> Result[(), Failed] <Alloc> {{
  got = match parse_args(["--name", "Ada"]) {{
    .ok(cfg) {{ cfg }}
    .err(_e) {{ GreetArgs(name: "") }}
  }}
  try expect {{ got.name == "Ada" }}
  try expect {{ got.greeting == "Hello" }}
  try expect {{ got.count == 1 }}
  try expect {{ got.loud == false }}

  rendered = run_cli(["--name=Smith", "--greeting", "Hi", "--count=3", "--loud"])
  expect {{ rendered == "Hi, Smith! (x3)" }}
}}

fn test_help_renders_doc_comments() -> Result[(), Failed] <Alloc> {{
  help_text = match parse_args(["--help"]) {{
    .err(.help(t)) {{ t }}
    _ {{ "" }}
  }}
  try expect {{ help_text == Cli[GreetArgs].help("{name}") }}
  try expect {{ contains(help_text, "{name}") }}
  try expect {{ contains(help_text, "Person or group to greet.") }}
  expect {{ contains(help_text, "--count") }}
}}

fn test_errors_for_missing_and_unknown_flags() -> Result[(), Failed] <Alloc> {{
  missing = match parse_args([]) {{
    .err(.missing_required(_)) {{ true }}
    _ {{ false }}
  }}
  try expect {{ missing }}

  unknown = match parse_args(["--name", "Ada", "--bogus"]) {{
    .err(.unknown_flag(_)) {{ true }}
    _ {{ false }}
  }}
  expect {{ unknown }}
}}
"#
    );
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn ml_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use std.project (Package)

package = Package(name: "{name}")
"#
    );
    let main = r#"use std.autodiff (value_and_grad)
use std.console (Console, print)

pub struct Line {
  pub slope: f64
  pub intercept: f64
}

pub fn predict(m: Line, x: f64) -> f64 {
  m.slope * x + m.intercept
}

pub fn mse(m: Line, xs: [5]f64, ys: [5]f64) -> f64 {
  mean(for i {
    diff = predict(m, xs[i]) - ys[i]
    diff * diff
  })
}

pub fn fit(xs: [5]f64, ys: [5]f64, lr: f64, steps: Nat) -> (Line, f64) {
  mut model = Line(slope: 0.0, intercept: 0.0)
  mut last_loss: f64 = mse(model, xs, ys)
  loop _ in 0..steps {
    (loss, g) = value_and_grad(model) { m -> mse(m, xs, ys) }
    last_loss = loss
    model = Line(
      slope: model.slope - lr * g.slope,
      intercept: model.intercept - lr * g.intercept,
    )
  }
  (model, last_loss)
}

fn main() <Console, Alloc> {
  // True relationship: y = 2.5 * x + 1.0
  xs: [5]f64 = [0.0, 1.0, 2.0, 3.0, 4.0]
  ys: [5]f64 = [1.0, 3.5, 6.0, 8.5, 11.0]
  (line, loss) = fit(xs, ys, 0.05, 500)
  print("slope={line.slope} intercept={line.intercept} loss={loss}")
}
"#
    .to_string();
    let test = r#"use main (fit)
use std.float (abs)
use std.test (Failed, expect)

fn test_gradient_descent_converges() -> Result[(), Failed] {
  xs: [5]f64 = [0.0, 1.0, 2.0, 3.0, 4.0]
  ys: [5]f64 = [1.0, 3.5, 6.0, 8.5, 11.0]
  (line, loss) = fit(xs, ys, 0.05, 500)
  try expect { abs(line.slope - 2.5) < 0.001 }
  try expect { abs(line.intercept - 1.0) < 0.001 }
  expect { loss < 0.0001 }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}

fn os_files(name: &str) -> Vec<(&'static str, String)> {
    let project = format!(
        r#"use std.fs (Fs)
use std.process (Process, run)
use std.project (Package, build)

package = Package(name: "{name}", target: .aarch64_none)

pub fn boot() -> Result[(), str] <Fs, Process, Alloc> {{
  kernel = match build(package) {{
    .ok(k) {{ k }}
    .err(e) {{ return "{{e}}" }}
  }}
  code = match run(
    "qemu-system-aarch64",
    ["-M", "virt", "-cpu", "cortex-a53", "-nographic", "-nic", "none", "-monitor", "none", "-serial", "stdio", "-kernel", kernel.path],
  ) {{
    .ok(c) {{ c }}
    .err(e) {{ return "{{e}}" }}
  }}
  if code == 0 {{ () }} else {{ "qemu exited with {{code}}" }}
}}
"#
    );
    let main = r#"use std.hw (Hardware)
use std.hw

pub fn uart_write(msg: str) <Hardware> {
  loop b in msg {
    hw.mmio_write_u8(0x0900_0000, b)
  }
}

fn main() <Hardware> {
  uart_write("Hello from Smith OS!\n")
}
"#
    .to_string();
    let test = r#"use main (uart_write)
use std.hw (Hardware)
use std.list (freeze, push)
use std.test (Failed, expect)
use std.text (from_utf8)

fn test_uart_writes_exact_bytes_to_pl011() -> Result[(), Failed] <Alloc> {
  mut addrs: List[u64] = []
  mut bytes: List[u8] = []
  Hardware(
    mmio_write_u8: fn(addr, val) {
      push(mut addrs, addr)
      push(mut bytes, val)
    },
    mmio_read_u8: fn(_addr) { 0 },
    mmio_write_u32: fn(_addr, _val) { },
    mmio_read_u32: fn(_addr) { 0 },
    halt: { },
    body: { uart_write("Hello from Smith OS!\n") },
  )
  try expect { addrs.size == 21 }
  mut all_pl011 = true
  loop addr in addrs {
    if addr != 0x0900_0000 {
      all_pl011 = false
    }
  }
  try expect { all_pl011 }
  text = match from_utf8(freeze(take bytes)) {
    .ok(s) { s }
    .err(_e) { "" }
  }
  expect { text == "Hello from Smith OS!\n" }
}
"#
    .to_string();
    vec![
        ("project.smith", project),
        ("main.smith", main),
        ("main_test.smith", test),
    ]
}
