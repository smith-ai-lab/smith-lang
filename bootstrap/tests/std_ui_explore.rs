//! Temporal UI exploration (`std.ui.explore`): LTL combinators (`always`,
//! `eventually`, `implies`, `both`, `either`, `negate`, `next`), interactive
//! element extractors, structural/a11y/WCAG contrast invariants, and
//! deterministic trace shrinking.

use smith::{lower, scalar};

use crate::Test;
use crate::cli::{folder, smith, stderr};

pub const ONCE: &[Test] = &[
    (
        "ui_explore_extractors_find_links_buttons_forms_and_inputs",
        ui_explore_extractors_find_links_buttons_forms_and_inputs,
    ),
    (
        "ui_explore_structural_overflow_a11y_and_wcag_contrast_checks",
        ui_explore_structural_overflow_a11y_and_wcag_contrast_checks,
    ),
    (
        "ui_explore_ltl_combinators_over_traces",
        ui_explore_ltl_combinators_over_traces,
    ),
    (
        "ui_explore_catches_broken_invariant_and_shrinks_trace_deterministically",
        ui_explore_catches_broken_invariant_and_shrinks_trace_deterministically,
    ),
    (
        "ui_explore_catches_unsatisfied_eventually_and_shrinks_trace",
        ui_explore_catches_unsatisfied_eventually_and_shrinks_trace,
    ),
];

pub const MACHINE: &[Test] = &[(
    "smith_test_runs_temporal_ui_exploration",
    smith_test_runs_temporal_ui_exploration,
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

fn ui_explore_extractors_find_links_buttons_forms_and_inputs() {
    let source = r##"use std.console (Console, print)
use std.ui.explore (extract_buttons, extract_forms, extract_inputs, extract_links)
use std.view (parse)

fn main() <Console, Alloc> {
  html = "<main><nav><a id=\"home-link\" href=\"/home\" data-smith-click=\"go_home\">Home</a></nav><form id=\"signup\" data-smith-submit=\"submit_signup\"><label for=\"email\">Email</label><input id=\"email\" name=\"email\" type=\"email\" value=\"ada@example.com\" data-smith-input=\"on_email\"><input id=\"agree\" name=\"agree\" type=\"checkbox\" checked data-smith-change=\"on_agree\"><button id=\"save\" data-smith-click=\"save_now\">Save</button><button id=\"off\" disabled data-smith-click=\"nope\">Off</button></form></main>"
  match parse(html) {
    .ok(root) {
      links = extract_links(root)
      buttons = extract_buttons(root)
      forms = extract_forms(root)
      inputs = extract_inputs(root)
      if links.size >= 1 {
        print("links={links.size} href={links[0].href} act={links[0].action}")
      }
      if buttons.size >= 2 {
        print("buttons={buttons.size} b0={buttons[0].id}:{buttons[0].disabled} b1={buttons[1].id}:{buttons[1].disabled}")
      }
      if forms.size >= 1 {
        print("forms={forms.size} f0={forms[0].id}:{forms[0].submit_action}:{forms[0].fields.size}")
      }
      if inputs.size >= 2 {
        print("inputs={inputs.size} i0={inputs[0].name}={inputs[0].value} i1={inputs[1].name}={inputs[1].checked}")
      }
    }
    .err(e) { print("parse_err: {e}\n") }
  }
}
"##;
    let out = run_smith(source);
    assert!(
        out.contains("links=1 href=/home act=go_home"),
        "expected link extraction, got:\n{out}"
    );
    assert!(
        out.contains("buttons=2 b0=save:false b1=off:true"),
        "expected button extraction, got:\n{out}"
    );
    assert!(
        out.contains("forms=1 f0=signup:submit_signup:2"),
        "expected form extraction, got:\n{out}"
    );
    assert!(
        out.contains("inputs=2 i0=email=ada@example.com i1=agree=true"),
        "expected input extraction, got:\n{out}"
    );
}

fn ui_explore_structural_overflow_a11y_and_wcag_contrast_checks() {
    let source = r##"use std.console (Console, print)
use std.style (css_color, hex)
use std.ui.explore (
  ContrastPair,
  check_a11y,
  check_horizontal_overflow,
  check_token_contrast,
  check_view_contrast,
  contrast_ratio,
)
use std.view (layout, parse)

fn ok_or_err(opt: Option[str]) -> str <Alloc> {
  match opt {
    .none { "ok" }
    .some(msg) { "err:{msg}" }
  }
}

fn check_html_a11y(html: str) -> str <Alloc> {
  match parse(html) {
    .ok(n) { ok_or_err(check_a11y(n)) }
    .err(_) { "parse_err" }
  }
}

fn check_html_contrast(html: str) -> str <Alloc> {
  match parse(html) {
    .ok(n) { ok_or_err(check_view_contrast(layout(n, 360.0, 200.0))) }
    .err(_) { "parse_err" }
  }
}

fn main() <Console, Alloc> {
  // 1. Horizontal overflow check via std.view.layout
  ok_html = "<div style=\"width: 300px; height: 40px\">Fits</div>"
  bad_html = "<div style=\"width: 420px; height: 40px\">Too wide</div>"
  match parse(ok_html) {
    .ok(n) { print("overflow_ok={ok_or_err(check_horizontal_overflow(layout(n, 360.0, 640.0), 360.0))}\n") }
    .err(_) { }
  }
  match parse(bad_html) {
    .ok(n) { print("overflow_bad={ok_or_err(check_horizontal_overflow(layout(n, 360.0, 640.0), 360.0))}\n") }
    .err(_) { }
  }

  // 2. ARIA / landmark / list / label checks
  good_a11y = "<main><ul><li>One</li></ul><label for=\"u\">User</label><input id=\"u\" type=\"text\"><button>Go</button><img src=\"a.png\" alt=\"Logo\"></main>"
  dup_main = "<div><main>A</main><main>B</main></div>"
  bad_list = "<div><ul><div>Not li</div></ul></div>"
  bad_btn = "<main><button id=\"icon\"></button></main>"
  bad_input = "<main><input id=\"unlabeled\" type=\"text\"></main>"
  bad_img = "<main><img src=\"x.png\"></main>"
  dup_id = "<main><div id=\"x\">A</div><div id=\"x\">B</div></main>"

  print("a11y_good={check_html_a11y(good_a11y)}\n")
  print("a11y_dup_main={check_html_a11y(dup_main)}\n")
  print("a11y_bad_list={check_html_a11y(bad_list)}\n")
  print("a11y_bad_btn={check_html_a11y(bad_btn)}\n")
  print("a11y_bad_input={check_html_a11y(bad_input)}\n")
  print("a11y_bad_img={check_html_a11y(bad_img)}\n")
  print("a11y_dup_id={check_html_a11y(dup_id)}\n")

  // 3. WCAG contrast checks using std.style color tokens (light & dark)
  fg = css_color("--text", hex("#111111"), dark: .some(hex("#222222")))
  bg = css_color("--surface", hex("#ffffff"), dark: .some(hex("#18181b")))
  bw = contrast_ratio(hex("#000000"), hex("#ffffff"))
  print("bw_ratio_ok={bw > 20.9 and bw < 21.1}\n")
  pairs = [ContrastPair(name: "body", fg: fg, bg: bg, min_ratio: 4.5)]
  print("tok_light={ok_or_err(check_token_contrast(pairs, dark: false))}\n")
  print("tok_dark={ok_or_err(check_token_contrast(pairs, dark: true))}\n")

  // 4. Computed view contrast check over std.view.LayoutBox
  good_c = "<div style=\"background: #ffffff; color: #111111\">Readable</div>"
  bad_c = "<div style=\"background: #eeeeee; color: #cccccc\">Faint</div>"
  print("view_c_good={check_html_contrast(good_c)}\n")
  print("view_c_bad={check_html_contrast(bad_c)}\n")
}
"##;
    let out = run_smith(source);
    assert!(out.contains("overflow_ok=ok\n"), "out:\n{out}");
    assert!(
        out.contains("overflow_bad=err:horizontal overflow"),
        "out:\n{out}"
    );
    assert!(out.contains("a11y_good=ok\n"), "out:\n{out}");
    assert!(out.contains("a11y_dup_main=err:a11y:"), "out:\n{out}");
    assert!(out.contains("a11y_bad_list=err:a11y:"), "out:\n{out}");
    assert!(out.contains("a11y_bad_btn=err:a11y:"), "out:\n{out}");
    assert!(out.contains("a11y_bad_input=err:a11y:"), "out:\n{out}");
    assert!(out.contains("a11y_bad_img=err:a11y:"), "out:\n{out}");
    assert!(out.contains("a11y_dup_id=err:a11y:"), "out:\n{out}");
    assert!(out.contains("bw_ratio_ok=true\n"), "out:\n{out}");
    assert!(out.contains("tok_light=ok\n"), "out:\n{out}");
    assert!(
        out.contains("tok_dark=err:WCAG contrast violation"),
        "out:\n{out}"
    );
    assert!(out.contains("view_c_good=ok\n"), "out:\n{out}");
    assert!(
        out.contains("view_c_bad=err:WCAG contrast violation"),
        "out:\n{out}"
    );
}

fn ui_explore_ltl_combinators_over_traces() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui, push_url, render)
use std.ui.explore (
  UiApp,
  always,
  both,
  either,
  eventually,
  explore,
  implies,
  negate,
  next,
  no_horizontal_overflow,
  prop,
  valid_a11y,
  wcag_contrast,
)

struct StepperApp {}

struct StepperModel {
  stage: Nat
}

impl UiApp[StepperApp, StepperModel] {
  fn init(app: StepperApp) -> StepperModel <Ui, Alloc> {
    _ = app
    render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"next\" data-smith-click=\"advance\">Next</button></main>")
    StepperModel(stage: 0)
  }

  fn on_event(app: StepperApp, model: mut StepperModel, action: str, payload: str) <Ui, Alloc> {
    _ = app
    _ = payload
    if action == "advance" {
      if model.stage == 0 {
        model.stage = 1
        push_url("/step1")
        render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"next\" data-smith-click=\"advance\">Finish</button></main>")
      } else if model.stage == 1 {
        model.stage = 2
        push_url("/done")
        render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><p>Done</p></main>")
      }
    }
  }
}

fn main() <Console, Alloc> {
  spec = both(
    always(both(no_horizontal_overflow(), both(valid_a11y(), wcag_contrast()))),
    both(
      implies(
        prop("at_root") { s -> s.location == "/" },
        next(prop("at_step1") { s -> s.location == "/step1" }),
      ),
      both(
        eventually(prop("reached_done") { s -> s.location == "/done" }),
        always(either(
          prop("is_root_or_step1") { s -> s.location == "/" or s.location == "/step1" },
          negate(prop("still_at_root") { s -> s.location == "/" }),
        )),
      ),
    ),
  )
  match explore(StepperApp(), spec, viewport_width: 360.0, viewport_height: 640.0, trials: 4, max_steps: 4, seed: 1) {
    .ok(_) { print("ltl_ok\n") }
    .err(f) { print("ltl_err: {f.check}\n") }
  }
}
"##;
    let out = run_smith(source);
    assert_eq!(out.trim(), "ltl_ok", "unexpected output:\n{out}");
}

fn ui_explore_catches_broken_invariant_and_shrinks_trace_deterministically() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui, render)
use std.ui.explore (
  UiApp,
  always,
  both,
  explore,
  no_horizontal_overflow,
  valid_a11y,
)

// Buggy cart app: clicking "add" twice triggers a horizontal overflow banner,
// while "noop" does nothing. Autonomous exploration should find the bug and
// shrink any noisy trace (with noop clicks) down to the exact 2-step sequence.
struct BuggyCartApp {}

struct CartModel {
  count: Nat
}

impl UiApp[BuggyCartApp, CartModel] {
  fn init(app: BuggyCartApp) -> CartModel <Ui, Alloc> {
    _ = app
    render("<main style=\"width: 300px\"><button id=\"noop\" data-smith-click=\"noop\">Ping</button><button id=\"add\" data-smith-click=\"add\">Add</button></main>")
    CartModel(count: 0)
  }

  fn on_event(app: BuggyCartApp, model: mut CartModel, action: str, payload: str) <Ui, Alloc> {
    _ = app
    _ = payload
    if action == "add" and model.count < 100 {
      model.count = model.count + 1
    }
    if model.count >= 2 {
      render("<main style=\"width: 500px\"><button id=\"noop\" data-smith-click=\"noop\">Ping</button><button id=\"add\" data-smith-click=\"add\">Add</button></main>")
    } else {
      render("<main style=\"width: 300px\"><button id=\"noop\" data-smith-click=\"noop\">Ping</button><button id=\"add\" data-smith-click=\"add\">Add</button></main>")
    }
  }
}

fn main() <Console, Alloc> {
  spec = always(both(no_horizontal_overflow(), valid_a11y()))
  r1 = explore(BuggyCartApp(), spec, viewport_width: 360.0, viewport_height: 640.0, trials: 15, max_steps: 10, seed: 42)
  r2 = explore(BuggyCartApp(), spec, viewport_width: 360.0, viewport_height: 640.0, trials: 15, max_steps: 10, seed: 42)
  match r1 {
    .ok(_) { print("unexpected_ok\n") }
    .err(f1) {
      print("f1={f1.check}\n")
      match r2 {
        .ok(_) { print("r2_unexpected_ok\n") }
        .err(f2) {
          print("deterministic={f1.check == f2.check}\n")
        }
      }
    }
  }
}
"##;
    let out = run_smith(source);
    assert!(
        out.contains("horizontal overflow"),
        "expected horizontal overflow failure, got:\n{out}"
    );
    assert!(
        out.contains("steps: 2,"),
        "expected trace to shrink to exactly 2 steps, got:\n{out}"
    );
    assert!(
        out.contains("trace: [click_button(\"add\", \"add\"), click_button(\"add\", \"add\")]"),
        "expected minimal 2-step add trace, got:\n{out}"
    );
    assert!(
        out.contains("deterministic=true"),
        "expected deterministic replay, got:\n{out}"
    );
}

fn ui_explore_catches_unsatisfied_eventually_and_shrinks_trace() {
    let source = r##"use std.console (Console, print)
use std.ui (Ui, push_url, render)
use std.ui.explore (
  UiApp,
  always,
  eventually,
  explore,
  implies,
  prop,
)

// Buggy checkout flow: clicking "checkout" enters `/checkout`, where clicking
// "confirm" never advances to `/confirmed`. Spec requires:
// `always(implies(at_checkout, eventually(at_confirmed)))`.
// Shrinking must keep the single "checkout" click (since removing it makes
// the premise false!) and drop all other noisy actions.
struct StuckCheckoutApp {}

struct CheckoutModel {
  in_checkout: bool
}

impl UiApp[StuckCheckoutApp, CheckoutModel] {
  fn init(app: StuckCheckoutApp) -> CheckoutModel <Ui, Alloc> {
    _ = app
    render("<main><button id=\"browse\" data-smith-click=\"browse\">Browse</button><button id=\"checkout\" data-smith-click=\"checkout\">Checkout</button></main>")
    CheckoutModel(in_checkout: false)
  }

  fn on_event(app: StuckCheckoutApp, model: mut CheckoutModel, action: str, payload: str) <Ui, Alloc> {
    _ = app
    _ = payload
    if action == "checkout" and not model.in_checkout {
      model.in_checkout = true
      push_url("/checkout")
      render("<main><button id=\"confirm\" data-smith-click=\"confirm\">Confirm</button></main>")
    }
  }
}

fn main() <Console, Alloc> {
  spec = always(implies(
    prop("at_checkout") { s -> s.location == "/checkout" },
    eventually(prop("at_confirmed") { s -> s.location == "/confirmed" }),
  ))
  match explore(StuckCheckoutApp(), spec, trials: 12, max_steps: 8, seed: 7) {
    .ok(_) { print("unexpected_ok\n") }
    .err(f) { print("err={f.check}\n") }
  }
}
"##;
    let out = run_smith(source);
    assert!(
        out.contains("eventually(at_confirmed) was never satisfied"),
        "expected unsatisfied eventually failure, got:\n{out}"
    );
    assert!(
        out.contains("steps: 1,"),
        "expected trace to shrink to 1 step (entering checkout), got:\n{out}"
    );
    assert!(
        out.contains("trace: [click_button(\"checkout\", \"checkout\")]"),
        "expected minimal checkout trace, got:\n{out}"
    );
}

fn smith_test_runs_temporal_ui_exploration() {
    let dir = folder("std_ui_explore_cli");
    let src = dir.join("app_test.smith");
    std::fs::write(
        &src,
        r##"use std.test (Failed)
use std.ui (Ui, render)
use std.ui.explore (UiApp, always, both, explore, no_horizontal_overflow, valid_a11y, wcag_contrast)

struct PingApp {}

impl UiApp[PingApp, ()] {
  fn init(app: PingApp) -> () <Ui, Alloc> {
    _ = app
    render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"ok\" data-smith-click=\"ping\">Ping</button></main>")
  }

  fn on_event(app: PingApp, model: mut (), action: str, payload: str) <Ui, Alloc> {
    _ = app
    _ = model
    _ = action
    _ = payload
    render("<main style=\"width: 300px; background: #ffffff; color: #111111\"><button id=\"ok\" data-smith-click=\"ping\">Pong</button></main>")
  }
}

fn test_ui_invariants() -> Result[(), Failed] {
  spec = always(both(no_horizontal_overflow(), both(valid_a11y(), wcag_contrast())))
  explore(PingApp(), spec, viewport_width: 360.0, viewport_height: 640.0, trials: 5, max_steps: 4, seed: 1)
}
"##,
    )
    .unwrap();

    let out = smith(&dir, &["test", src.to_str().unwrap()]);
    assert!(
        out.status.success(),
        "smith test failed:\nstdout:\n{}\nstderr:\n{}",
        String::from_utf8_lossy(&out.stdout),
        stderr(&out),
    );
}
