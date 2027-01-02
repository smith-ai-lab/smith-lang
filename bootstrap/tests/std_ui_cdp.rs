//! Optional headless Chromium Chrome DevTools Protocol (CDP) driver
//! (`std.ui.cdp`): verifies that the exact same `std.ui.explore` temporal
//! `Formula` specs run unchanged against both the in-memory `Ui` handler and
//! the CDP driver over HTTP `/json` + RFC 6455 WebSocket JSON-RPC, capturing
//! failing action traces and base64-decoded PNG screenshots on violation.

use std::net::TcpListener;
use std::process::{Child, Command, Stdio};

use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "ui_cdp_parse_ws_url_and_chromium_args",
        ui_cdp_parse_ws_url_and_chromium_args,
    ),
    (
        "ui_cdp_same_formula_spec_passes_in_memory_and_over_cdp",
        ui_cdp_same_formula_spec_passes_in_memory_and_over_cdp,
    ),
    (
        "ui_cdp_captures_action_trace_and_png_screenshot_on_failure",
        ui_cdp_captures_action_trace_and_png_screenshot_on_failure,
    ),
];

pub const MACHINE: &[Test] = &[(
    "ui_cdp_runs_against_real_headless_chromium_when_available",
    ui_cdp_runs_against_real_headless_chromium_when_available,
)];

fn run_smith(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("lower failed: {e:?}"));
    let out = scalar::run(&scalar::passes(&program));
    assert_eq!(
        out.status,
        0,
        "program exited with {}:\nstdout:\n{}",
        out.status,
        String::from_utf8_lossy(&out.stdout),
    );
    String::from_utf8_lossy(&out.stdout).into_owned()
}

/// Shared Smith mock CDP server implemented as an in-memory `Net` effect
/// handler speaking real HTTP `/json`, RFC 6455 WebSocket upgrade and framing,
/// and CDP JSON-RPC (`Emulation.setDeviceMetricsOverride`, `Page.navigate`,
/// `Runtime.evaluate`, `Page.captureScreenshot`, plus unsolicited events).
const MOCK_CDP_NET_HARNESS: &str = r###"
fn bytes_starts_with(buf: Slice[Byte], prefix: str) -> bool {
  if buf.size < prefix.size { return false }
  loop i in 0..prefix.size {
    if buf[i] != prefix[i] { return false }
  }
  true
}

fn str_contains(hay: str, needle: str) -> bool {
  if needle.size == 0 { return true }
  if hay.size < needle.size { return false }
  limit = hay.size - needle.size + 1
  loop i in 0..limit {
    mut ok = true
    loop j in 0..needle.size {
      if hay[i + j] != needle[j] {
        ok = false
        break
      }
    }
    if ok { return true }
  }
  false
}

fn mock_str_bytes(s: str) -> List[Byte] <Alloc> {
  mut acc: List[Byte] = []
  loop i in 0..s.size {
    push(mut acc, s[i])
  }
  acc
}

fn mock_ws_server_text_frame(text: str) -> List[Byte] <Alloc> {
  payload = mock_str_bytes(text)
  mut frame: List[Byte] = []
  push(mut frame, 129)
  plen = payload.size
  if plen < 126 {
    lb: Byte = plen
    push(mut frame, lb)
  } else {
    push(mut frame, 126)
    push(mut frame, bit_and(shift_right(plen, 8), 255))
    push(mut frame, bit_and(plen, 255))
  }
  append(mut frame, payload)
  frame
}

fn mock_decode_client_ws_text(buf: Slice[Byte]) -> Option[str] <Alloc> {
  if buf.size < 6 { return .none }
  opcode = bit_and(buf[0], 15)
  if opcode != 1 { return .none }
  len7: Nat = bit_and(buf[1], 127)
  mut off: Nat = 2
  mut plen: Nat = len7
  if len7 == 126 {
    if buf.size < 8 { return .none }
    hi: Nat = buf[2]
    lo: Nat = buf[3]
    plen = bit_or(wrapping_shift_left(hi, 8), lo)
    off = 4
  }
  if off + 4 + plen > buf.size { return .none }
  m0 = buf[off]
  m1 = buf[off + 1]
  m2 = buf[off + 2]
  m3 = buf[off + 3]
  data_off = off + 4
  mut decoded: List[Byte] = []
  loop i in 0..plen {
    rem = i % 4
    mk: Byte = if rem == 0 { m0 } else if rem == 1 { m1 } else if rem == 2 { m2 } else { m3 }
    push(mut decoded, bit_xor(buf[data_off + i], mk))
  }
  match from_utf8(freeze(take decoded)) {
    .ok(s) { .some(s) }
    .err(_) { .none }
  }
}

struct MockRpcReq {
  id: u64 = 0
  method: str = ""
}

fn mock_snapshot_json(mode: Nat, stage: Nat) -> str <Alloc> {
  // mode 0: healthy checkout app (/ -> click buy -> /done)
  // mode 1: overflow bug after clicking buy
  // mode 2: stuck app (clicking never leaves /, violates eventually(/done))
  if mode == 0 {
    if stage == 0 {
      ##"{"location":"/","html":"<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"buy\" data-smith-click=\"buy\">Buy</button></main>","values":[],"checked":[],"boxes":[{"tag":"main","text":"","id":"","x":0,"y":0,"width":300,"height":80,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}},{"tag":"button","text":"Buy","id":"buy","x":10,"y":10,"width":80,"height":32,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}}]}"##
    } else {
      ##"{"location":"/done","html":"<main style=\"width: 300px; background: #ffffff; color: #111111\"><p>Confirmed</p></main>","values":[],"checked":[],"boxes":[{"tag":"main","text":"","id":"","x":0,"y":0,"width":300,"height":80,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}},{"tag":"p","text":"Confirmed","id":"","x":10,"y":10,"width":120,"height":24,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}}]}"##
    }
  } else if mode == 1 {
    if stage == 0 {
      ##"{"location":"/","html":"<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"buy\" data-smith-click=\"buy\">Buy</button></main>","values":[],"checked":[],"boxes":[{"tag":"main","text":"","id":"","x":0,"y":0,"width":300,"height":80,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}},{"tag":"button","text":"Buy","id":"buy","x":10,"y":10,"width":80,"height":32,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}}]}"##
    } else {
      ##"{"location":"/overflow","html":"<main style=\"width: 520px; background: #ffffff; color: #111111\"><p id=\"wide\">Wide</p></main>","values":[],"checked":[],"boxes":[{"tag":"main","text":"","id":"","x":0,"y":0,"width":520,"height":80,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}},{"tag":"p","text":"Wide","id":"wide","x":0,"y":0,"width":520,"height":24,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}}]}"##
    }
  } else {
    ##"{"location":"/","html":"<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"buy\" data-smith-click=\"buy\">Buy</button></main>","values":[],"checked":[],"boxes":[{"tag":"main","text":"","id":"","x":0,"y":0,"width":300,"height":80,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}},{"tag":"button","text":"Buy","id":"buy","x":10,"y":10,"width":80,"height":32,"fg":{"r":17,"g":17,"b":17,"a":255},"bg":{"r":255,"g":255,"b":255,"a":255}}]}"##
  }
}

fn with_mock_cdp[T](mode: Nat, body: fn() -> T <Net, Alloc>) -> T <Alloc> {
  mut stage: Nat = 0
  mut out_buf: List[Byte] = []
  mut out_pos: Nat = 0
  Net(
    listen_on: fn(_, _) { .err(.refused("mock")) },
    accept: fn(_) { .err(.refused("mock")) },
    stop: fn(l) { _ = Release.release(take l) },
    connect_to: fn(_, _) {
      out_buf = []
      out_pos = 0
      .ok(connection(10))
    },
    read: fn(_, most) {
      if out_pos >= out_buf.size {
        return .ok(.ended)
      }
      mut chunk: List[Byte] = []
      loop i in 0..out_buf.size {
        if i >= out_pos and chunk.size < most {
          push(mut chunk, out_buf[i])
        }
      }
      out_pos = wrapping_add(out_pos, chunk.size)
      if chunk.size >= 1 {
        .ok(.bytes(Chunk(bytes: chunk)))
      } else {
        .ok(.ended)
      }
    },
    write: fn(_, bytes) {
      if bytes_starts_with(bytes, "GET /json ") {
        json_body = ##"[{"id":"TEST1","type":"page","url":"http://127.0.0.1:8080/","webSocketDebuggerUrl":"ws://127.0.0.1:9222/devtools/page/TEST1"}]"##
        resp = "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {json_body.size}\r\nConnection: close\r\n\r\n{json_body}"
        out_buf = mock_str_bytes(resp)
        out_pos = 0
      } else if bytes_starts_with(bytes, "GET /devtools/page/TEST1 ") {
        resp = "HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: s3pPLMBiTxaQ9kYGzzhZRbK+xOo=\r\n\r\n"
        out_buf = mock_str_bytes(resp)
        out_pos = 0
      } else {
        match mock_decode_client_ws_text(bytes) {
          .none { }
          .some(req_text) {
            parsed: Result[MockRpcReq, ReadError] = from_json_as(
              req_text,
              json: Json(cases: .key, names: .written),
              unknown: .ignore,
            )
            match parsed {
              .err(_) { }
              .ok(req) {
                if req.method == "Emulation.setDeviceMetricsOverride" {
                  reply = "\{\"id\":{req.id},\"result\":\{\}\}"
                  append(mut out_buf, mock_ws_server_text_frame(reply))
                } else if req.method == "Page.navigate" {
                  stage = 0
                  evt = ##"{"method":"Page.loadEventFired","params":{"timestamp":1}}"##
                  reply = "\{\"id\":{req.id},\"result\":\{\"frameId\":\"F1\"\}\}"
                  append(mut out_buf, mock_ws_server_text_frame(evt))
                  append(mut out_buf, mock_ws_server_text_frame(reply))
                } else if req.method == "Runtime.evaluate" {
                  if str_contains(req_text, "readyState") {
                    reply = "\{\"id\":{req.id},\"result\":\{\"result\":\{\"type\":\"string\",\"value\":\"ok\"\}\}\}"
                    append(mut out_buf, mock_ws_server_text_frame(reply))
                  } else if str_contains(req_text, "el.click()") {
                    stage = wrapping_add(stage, 1)
                    reply = "\{\"id\":{req.id},\"result\":\{\"result\":\{\"type\":\"string\",\"value\":\"ok\"\}\}\}"
                    append(mut out_buf, mock_ws_server_text_frame(reply))
                  } else {
                    snap = mock_snapshot_json(mode, stage)
                    reply = "\{\"id\":{req.id},\"result\":\{\"result\":\{\"type\":\"string\",\"value\":{json_string(snap)}\}\}\}"
                    append(mut out_buf, mock_ws_server_text_frame(reply))
                  }
                } else if req.method == "Page.captureScreenshot" {
                  // Base64 of the 8-byte PNG signature: 89 50 4E 47 0D 0A 1A 0A
                  reply = "\{\"id\":{req.id},\"result\":\{\"data\":\"iVBORw0KGgo=\"\}\}"
                  append(mut out_buf, mock_ws_server_text_frame(reply))
                }
              }
            }
          }
        }
      }
      .ok(())
    },
    close: fn(c) { _ = Release.release(take c) },
    bind_to: fn(_, _) { .err(.refused("mock")) },
    send: fn(_, _, _) { .err(.refused("mock")) },
    receive: fn(_, _) { .err(.refused("mock")) },
    unbind: fn(s) { _ = Release.release(take s) },
    body: body,
  )
}
"###;

fn ui_cdp_parse_ws_url_and_chromium_args() {
    let source = r##"use std.console (Console, print)
use std.ui.cdp (chromium_args, parse_ws_url)

fn main() <Console, Alloc> {
  match parse_ws_url("ws://127.0.0.1:9222/devtools/page/ABC123") {
    .ok(ep) { print("ok1={ep.host}:{ep.port}{ep.path}\n") }
    .err(e) { print("err1={e}\n") }
  }
  match parse_ws_url("ws://localhost/devtools/browser") {
    .ok(ep) { print("ok2={ep.host}:{ep.port}{ep.path}\n") }
    .err(e) { print("err2={e}\n") }
  }
  match parse_ws_url("http://127.0.0.1:9222/json") {
    .ok(_) { print("bad_scheme=unexpected\n") }
    .err(e) { print("bad_scheme={e}\n") }
  }
  args = chromium_args("http://127.0.0.1:8080/", port: 9333, headless: true, no_sandbox: true)
  if args.size >= 2 {
    print("argc={args.size} a0={args[0]} a1={args[1]}\n")
  }
}
"##;
    let out = run_smith(source);
    assert!(
        out.contains("ok1=127.0.0.1:9222/devtools/page/ABC123\n"),
        "out:\n{out}"
    );
    assert!(
        out.contains("ok2=localhost:80/devtools/browser\n"),
        "out:\n{out}"
    );
    assert!(
        out.contains("bad_scheme=cdp invalid url:"),
        "out:\n{out}"
    );
    assert!(
        out.contains("a0=--headless=new a1=--remote-debugging-port=9333\n"),
        "out:\n{out}"
    );
}

fn ui_cdp_same_formula_spec_passes_in_memory_and_over_cdp() {
    let source = format!(
        r##"use std.bits (bit_and, bit_or, bit_xor, shift_right)
use std.console (Console, print)
use std.deserialize (ReadError)
use std.int (wrapping_add, wrapping_shift_left)
use std.json (Json, from_json_as, string as json_string)
use std.list (append, freeze, push)
use std.net (Chunk, Net, Release, connection)
use std.text (from_utf8)
use std.ui (Ui, push_url, render)
use std.ui.cdp (cdp_config, explore_cdp)
use std.ui.explore (
  UiApp,
  always,
  both,
  eventually,
  explore,
  implies,
  no_horizontal_overflow,
  prop,
  valid_a11y,
  wcag_contrast,
)

{MOCK_CDP_NET_HARNESS}

struct CheckoutApp {{}}
struct CheckoutModel {{ done: bool }}

impl UiApp[CheckoutApp, CheckoutModel] {{
  fn init(app: CheckoutApp) -> CheckoutModel <Ui, Alloc> {{
    _ = app
    render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"buy\" data-smith-click=\"buy\">Buy</button></main>")
    CheckoutModel(done: false)
  }}

  fn on_event(app: CheckoutApp, model: mut CheckoutModel, action: str, payload: str) <Ui, Alloc> {{
    _ = app
    _ = payload
    if action == "buy" {{
      model.done = true
      push_url("/done")
      render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><p>Confirmed</p></main>")
    }}
  }}
}}

fn main() <Console, Alloc> {{
  // One single temporal Formula specification, passed unchanged to both drivers.
  spec = both(
    always(both(no_horizontal_overflow(), both(valid_a11y(), wcag_contrast()))),
    always(implies(
      prop("at_root") {{ s -> s.location == "/" }},
      eventually(prop("confirmed") {{ s -> s.location == "/done" }}),
    )),
  )

  // 1. Run the temporal spec against the fast in-memory Ui handler.
  mem_res = explore(
    CheckoutApp(),
    spec,
    viewport_width: 360.0,
    viewport_height: 640.0,
    trials: 3,
    max_steps: 4,
    seed: 1,
  )
  match mem_res {{
    .ok(()) {{ print("mem=ok\n") }}
    .err(f) {{ print("mem=err:{{f.check}}\n") }}
  }}

  // 2. Run the EXACT SAME temporal spec unchanged against the CDP driver.
  cfg = cdp_config(
    "http://127.0.0.1:8080/",
    port: 9222,
    viewport_width: 360.0,
    viewport_height: 640.0,
    trials: 2,
    max_steps: 4,
    seed: 1,
  )
  cdp_res = with_mock_cdp(0) {{ explore_cdp(cfg, spec) }}
  match cdp_res {{
    .ok(()) {{ print("cdp=ok\n") }}
    .err(f) {{ print("cdp=err:{{f.check}}\n") }}
  }}
}}
"##
    );
    let out = run_smith(&source);
    assert!(out.contains("mem=ok\n"), "in-memory explore failed:\n{out}");
    assert!(out.contains("cdp=ok\n"), "CDP explore failed:\n{out}");
}

fn ui_cdp_captures_action_trace_and_png_screenshot_on_failure() {
    let source = format!(
        r##"use std.bits (bit_and, bit_or, bit_xor, shift_right)
use std.console (Console, print)
use std.deserialize (ReadError)
use std.fs (memory, read_all)
use std.int (wrapping_add, wrapping_shift_left)
use std.json (Json, from_json_as, string as json_string)
use std.list (append, freeze, push)
use std.net (Chunk, Net, Release, connection)
use std.text (from_utf8)
use std.ui.cdp (cdp_config, explore_cdp, explore_cdp_report, save_screenshot)
use std.ui.explore (
  always,
  both,
  eventually,
  implies,
  no_horizontal_overflow,
  prop,
  valid_a11y,
  wcag_contrast,
)

{MOCK_CDP_NET_HARNESS}

fn main() <Console, Alloc> {{
  cfg = cdp_config(
    "http://127.0.0.1:8080/",
    port: 9222,
    viewport_width: 360.0,
    viewport_height: 640.0,
    trials: 1,
    max_steps: 3,
    seed: 1,
    capture_screenshot: true,
  )

  // Case A: horizontal overflow invariant fails after clicking Buy, with PNG screenshot + save_screenshot.
  inv_spec = always(both(no_horizontal_overflow(), both(valid_a11y(), wcag_contrast())))
  rep_a = with_mock_cdp(1) {{ explore_cdp_report(cfg, inv_spec) }}
  match rep_a {{
    .ok(.failed(f)) {{
      print("a_reason={{f.reason}}\n")
      print("a_steps={{f.actions.size}} a_trace={{f.trace}}\n")
      match f.screenshot_png {{
        .some(png) {{
          is_png = png.size == 8 and png[0] == 137 and png[1] == 80 and png[2] == 78 and png[3] == 71
          print("a_png_ok={{is_png}} len={{png.size}}\n")
          saved_len = memory([]) {{
            _ = save_screenshot("/tmp/fail.png", png)
            match read_all("/tmp/fail.png") {{
              .ok(b) {{ b.size }}
              .err(_) {{ 0 }}
            }}
          }}
          print("a_saved={{saved_len}}\n")
        }}
        .none {{ print("a_png_ok=false\n") }}
      }}
    }}
    .ok(.passed) {{ print("a=unexpected_pass\n") }}
    .err(e) {{ print("a_cdp_err={{e}}\n") }}
  }}

  // Case B: temporal eventually(/done) fails, reporting action trace and screenshot_bytes via explore_cdp.
  liveness_spec = always(implies(
    prop("at_root") {{ s -> s.location == "/" }},
    eventually(prop("confirmed") {{ s -> s.location == "/done" }}),
  ))
  res_b = with_mock_cdp(2) {{ explore_cdp(cfg, liveness_spec) }}
  match res_b {{
    .err(f) {{ print("b_err={{f.check}}\n") }}
    .ok(()) {{ print("b=unexpected_pass\n") }}
  }}
}}
"##
    );
    let out = run_smith(&source);
    assert!(
        out.contains("a_reason=horizontal overflow"),
        "expected horizontal overflow failure, got:\n{out}"
    );
    assert!(
        out.contains("a_steps=1 a_trace=[click_button(\"buy\", \"buy\")]\n"),
        "expected 1-step click_button trace, got:\n{out}"
    );
    assert!(
        out.contains("a_png_ok=true len=8\n"),
        "expected decoded PNG bytes from captureScreenshot, got:\n{out}"
    );
    assert!(
        out.contains("a_saved=8\n"),
        "expected save_screenshot to persist 8 PNG bytes, got:\n{out}"
    );
    assert!(
        out.contains("b_err=eventually(confirmed) was never satisfied"),
        "expected eventually failure, got:\n{out}"
    );
    assert!(
        out.contains("steps: 0, screenshot_bytes: 8, trace: []"),
        "expected prefix-truncated minimal trace and screenshot_bytes in explore_cdp Failed message, got:\n{out}"
    );
}

struct ChildGuard(Child);

impl Drop for ChildGuard {
    fn drop(&mut self) {
        let _ = self.0.kill();
        let _ = self.0.wait();
    }
}

fn find_chromium() -> Option<&'static str> {
    for bin in ["google-chrome", "chromium", "chromium-browser"] {
        if let Ok(status) = Command::new(bin)
            .arg("--version")
            .stdout(Stdio::null())
            .stderr(Stdio::null())
            .status()
            && status.success()
        {
            return Some(bin);
        }
    }
    None
}

fn ui_cdp_runs_against_real_headless_chromium_when_available() {
    let Some(chrome) = find_chromium() else {
        eprintln!("skipping real headless Chromium CDP test: no chromium/google-chrome in PATH");
        return;
    };

    // Reserve an ephemeral localhost port for Chromium's remote debugging endpoint.
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    drop(listener);

    let dir = folder("std_ui_cdp_chromium");
    let profile_dir = dir.join("chrome-profile");
    std::fs::create_dir_all(&profile_dir).unwrap();

    let child = Command::new(chrome)
        .args([
            "--headless=new",
            "--no-sandbox",
            "--disable-gpu",
            "--no-first-run",
            "--no-default-browser-check",
            "--disable-background-networking",
            &format!("--remote-debugging-port={port}"),
            &format!("--user-data-dir={}", profile_dir.display()),
            "about:blank",
        ])
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .spawn()
        .expect("failed to launch headless Chromium");

    // Wait briefly for Chromium's /json endpoint to start accepting connections.
    let mut ready = false;
    for _ in 0..50 {
        if std::net::TcpStream::connect(("127.0.0.1", port)).is_ok() {
            ready = true;
            break;
        }
        std::thread::sleep(std::time::Duration::from_millis(100));
    }
    let _guard = ChildGuard(child);
    if !ready {
        eprintln!("skipping real headless Chromium CDP test: remote-debugging-port did not open");
        return;
    }

    let page_url = "data:text/html,%3C!doctype%20html%3E%3Chtml%3E%3Cbody%20style%3D%22margin%3A0%3Bbackground%3A%23ffffff%3Bcolor%3A%23111111%22%3E%3Cmain%20style%3D%22width%3A300px%22%3E%3Cbutton%20id%3D%22go%22%20data-smith-click%3D%22go%22%20style%3D%22color%3A%23111111%3Bbackground%3A%23ffffff%22%20onclick%3D%22document.getElementById('msg').textContent%3D'Done'%22%3EGo%3C%2Fbutton%3E%3Cp%20id%3D%22msg%22%3EPending%3C%2Fp%3E%3C%2Fmain%3E%3C%2Fbody%3E%3C%2Fhtml%3E";

    let prog_src = dir.join("cdp_live.smith");
    std::fs::write(
        &prog_src,
        format!(
            r##"use std.console (Console, print)
use std.net (Net)
use std.ui.cdp (cdp_config, explore_cdp, explore_cdp_report)
use std.ui.explore (always, both, no_horizontal_overflow, prop, valid_a11y, wcag_contrast)

fn main() <Console, Net, Alloc> {{
  cfg = cdp_config(
    "{page_url}",
    port: {port},
    viewport_width: 360.0,
    viewport_height: 640.0,
    trials: 1,
    max_steps: 2,
    seed: 1,
    capture_screenshot: true,
  )

  pass_spec = always(both(no_horizontal_overflow(), both(valid_a11y(), wcag_contrast())))
  match explore_cdp(cfg, pass_spec) {{
    .ok(()) {{ print("live_pass=ok\n") }}
    .err(f) {{ print("live_pass=err:{{f.check}}\n") }}
  }}

  fail_spec = always(prop("never_true") {{ _ -> false }})
  match explore_cdp_report(cfg, fail_spec) {{
    .ok(.failed(f)) {{
      match f.screenshot_png {{
        .some(png) {{
          is_png = png.size > 100 and png[0] == 137 and png[1] == 80 and png[2] == 78 and png[3] == 71
          print("live_png={{is_png}} bytes={{png.size}}\n")
        }}
        .none {{ print("live_png=none\n") }}
      }}
    }}
    .ok(.passed) {{ print("live_png=unexpected_pass\n") }}
    .err(e) {{ print("live_png=cdp_err:{{e}}\n") }}
  }}
}}
"##
        ),
    )
    .unwrap();

    let bin = dir.join("cdp_live");
    let build = smith(
        &dir,
        &[
            "build",
            prog_src.to_str().unwrap(),
            "-o",
            bin.to_str().unwrap(),
        ],
    );
    assert!(
        build.status.success(),
        "smith build failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&build.stdout),
        stderr(&build),
    );

    let run = crate::clock::output_within(&mut Command::new(&bin), true)
        .expect("failed to run cdp_live binary");
    let stdout = String::from_utf8_lossy(&run.stdout);
    let err = String::from_utf8_lossy(&run.stderr);
    assert!(
        run.status.success(),
        "cdp_live failed (status {:?}):\nstdout:\n{stdout}\nstderr:\n{err}",
        run.status.code(),
    );
    assert!(
        stdout.contains("live_pass=ok\n"),
        "expected passing spec against live headless Chromium, got:\n{stdout}"
    );
    assert!(
        stdout.contains("live_png=true "),
        "expected real PNG screenshot from live headless Chromium, got:\n{stdout}"
    );
}
