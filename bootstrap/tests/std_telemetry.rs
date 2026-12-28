//! Tests for `std.telemetry` (`Log`, `Trace`, `capture`, `json`, and effect permissions).

use smith::{check, lower, scalar};

use crate::Test;
use crate::targets::{runnable, runs_as};

pub const ONCE: &[Test] = &[
    (
        "telemetry_capture_records_events_spans_nesting_attrs_and_value",
        telemetry_capture_records_events_spans_nesting_attrs_and_value,
    ),
    (
        "telemetry_json_emits_otel_cloud_logging_ndjson_with_escaping",
        telemetry_json_emits_otel_cloud_logging_ndjson_with_escaping,
    ),
    (
        "telemetry_effects_refused_without_permission",
        telemetry_effects_refused_without_permission,
    ),
];

pub const MACHINE: &[Test] = &[(
    "telemetry_native_matches_evaluator",
    telemetry_native_matches_evaluator,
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

fn telemetry_capture_records_events_spans_nesting_attrs_and_value() {
    let source = r#"use std.console (Console, print)
use std.telemetry (Log, Trace)
use std.telemetry

fn handle_item(id: str) -> Int <Log, Trace, Alloc> {
  telemetry.debug("before span", [telemetry.attr_bool("ready", true)])
  telemetry.span("handle_item", [telemetry.attr("item.id", id)]) {
    telemetry.info("processing item", [telemetry.attr("item.id", id), telemetry.attr_int("attempt", 2)])
    inner = telemetry.span("db_fetch", [telemetry.attr_float("timeout_s", 1.5)]) {
      telemetry.warn("slow query", [])
      42
    }
    telemetry.error("after inner", [])
    inner
  }
}

fn main() <Console, Alloc> {
  got = telemetry.capture {
    handle_item("item-7")
  }
  print("value:{got.value}")
  print("spans:{got.spans.size}")
  loop i in 0..got.spans.size {
    s = got.spans[i]
    print("span:{s.id}:{s.parent_id}:{s.name}:{s.closed}:{s.attrs.size}")
  }
  print("events:{got.events.size}")
  loop i in 0..got.events.size {
    e = got.events[i]
    print("event:{e.level}:{e.span_id}:{e.message}:{e.attrs.size}")
  }
  if got.spans.size > 0 {
    s0 = got.spans[0]
    if s0.attrs.size > 0 {
      print("attr0:{s0.attrs[0] == telemetry.attr("item.id", "item-7")}")
    }
  }
}
"#;
    let expected = concat!(
        "value:42\n",
        "spans:2\n",
        "span:1:.none:handle_item:true:1\n",
        "span:2:.some(1):db_fetch:true:1\n",
        "events:4\n",
        "event:.debug:.none:before span:1\n",
        "event:.info:.some(1):processing item:2\n",
        "event:.warn:.some(2):slow query:0\n",
        "event:.error:.some(1):after inner:0\n",
        "attr0:true\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn telemetry_json_emits_otel_cloud_logging_ndjson_with_escaping() {
    let source = r#"use std.console (Console, print)
use std.console
use std.telemetry (Log, Trace)
use std.telemetry

fn work() -> Int <Log, Trace, Alloc> {
  telemetry.debug("boot", [])
  telemetry.span("outer\"span", [telemetry.attr("k\\1", "a\nb")]) {
    telemetry.info("hello \"world\"", [
      telemetry.attr("user", "ada"),
      telemetry.attr_int("count", -7),
      telemetry.attr_float("latency_ms", 1.5),
      telemetry.attr_bool("ok", true),
    ])
    telemetry.span("inner", [telemetry.attr_bool("fast", false)]) {
      telemetry.warn("careful", [])
      telemetry.error("boom", [])
      99
    }
  }
}

fn main() <Console, Alloc> {
  got = console.capture {
    telemetry.json {
      work()
    }
  }
  print("value:{got.value}")
  print("stdout:{got.stdout.size}")
  print("stderr:{got.stderr.size}")
  loop i in 0..got.stderr.size {
    print(got.stderr[i])
  }

  to_stdout = console.capture {
    telemetry.json(to: .stdout) {
      telemetry.log(.info, "on stdout", [])
    }
  }
  print("to_stdout:{to_stdout.stdout.size}:{to_stdout.stderr.size}")
}
"#;
    let expected = concat!(
        "value:99\n",
        "stdout:0\n",
        "stderr:8\n",
        "{\"type\":\"log\",\"severity\":\"DEBUG\",\"severityNumber\":5,\"message\":\"boot\",\"attributes\":{}}\n",
        "{\"type\":\"span_start\",\"spanId\":1,\"name\":\"outer\\\"span\",\"attributes\":{\"k\\\\1\":\"a\\nb\"}}\n",
        "{\"type\":\"log\",\"severity\":\"INFO\",\"severityNumber\":9,\"message\":\"hello \\\"world\\\"\",\"spanId\":1,\"attributes\":{\"user\":\"ada\",\"count\":-7,\"latency_ms\":1.5,\"ok\":true}}\n",
        "{\"type\":\"span_start\",\"spanId\":2,\"parentSpanId\":1,\"name\":\"inner\",\"attributes\":{\"fast\":false}}\n",
        "{\"type\":\"log\",\"severity\":\"WARN\",\"severityNumber\":13,\"message\":\"careful\",\"spanId\":2,\"attributes\":{}}\n",
        "{\"type\":\"log\",\"severity\":\"ERROR\",\"severityNumber\":17,\"message\":\"boom\",\"spanId\":2,\"attributes\":{}}\n",
        "{\"type\":\"span_end\",\"spanId\":2}\n",
        "{\"type\":\"span_end\",\"spanId\":1}\n",
        "to_stdout:1:0\n",
    );
    assert_eq!(eval_stdout(source), expected);
}

fn telemetry_effects_refused_without_permission() {
    let missing_log = br#"use std.telemetry

fn bad() <Alloc> {
  telemetry.info("nope", [])
}

fn main() <Alloc> {
  bad()
}
"#;
    let err = check(missing_log).expect_err("expected missing Log effect error");
    let rendered = smith::diag::render("bad.smith", missing_log, &err);
    assert!(
        rendered.contains("Log"),
        "expected error to mention Log, got:\n{rendered}"
    );

    let missing_trace = br#"use std.telemetry

fn bad() <Alloc> {
  telemetry.span("nope", []) { }
}

fn main() <Alloc> {
  bad()
}
"#;
    let err = check(missing_trace).expect_err("expected missing Trace effect error");
    let rendered = smith::diag::render("bad.smith", missing_trace, &err);
    assert!(
        rendered.contains("Trace"),
        "expected error to mention Trace, got:\n{rendered}"
    );
}

fn telemetry_native_matches_evaluator() {
    let source = r#"use std.console (Console, print)
use std.console
use std.telemetry (Log, Trace)
use std.telemetry

fn handle_item(id: str) -> Int <Log, Trace, Alloc> {
  telemetry.span("handle_item", [telemetry.attr("item.id", id)]) {
    telemetry.info("processing item", [telemetry.attr("item.id", id)])
    7
  }
}

fn main() <Console, Alloc> {
  cap = telemetry.capture { handle_item("42") }
  print("cap:{cap.value}:{cap.spans.size}:{cap.events.size}")
  js = console.capture {
    telemetry.json { handle_item("42") }
  }
  print("json:{js.value}:{js.stderr.size}")
  loop i in 0..js.stderr.size {
    print(js.stderr[i])
  }
}
"#;
    let program = lower(source.as_bytes()).unwrap_or_else(|e| {
        panic!(
            "lower failed:\n{}",
            smith::diag::render("test.smith", source.as_bytes(), &e)
        )
    });
    let outcome = scalar::run(&scalar::passes(&program));
    assert_eq!(outcome.status, 0);
    for target in runnable() {
        runs_as(source.as_bytes(), target, &outcome);
    }
}
