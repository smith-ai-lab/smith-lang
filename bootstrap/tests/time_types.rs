//! A point in time and a span of time are types of their own, each holding one
//! unit in a private field, so that a time that is the wrong thing cannot be
//! written. Each wrong program is refused where it is written, with a message
//! that says what is wrong, and a right one is accepted and gives the right
//! answer when it runs.

use smith::diag::{Error, Pos};
use smith::scalar::{self, Outcome};
use smith::{check, lower};

use crate::Test;
use crate::generate::{self, Gen};

pub const ONCE: &[Test] = &[
    (
        "a_wrong_use_of_a_point_or_a_span_is_refused_where_it_is_written_and_says_what_is_wrong",
        a_wrong_use_of_a_point_or_a_span_is_refused_where_it_is_written_and_says_what_is_wrong,
    ),
    (
        "a_number_is_refused_where_a_point_or_a_span_is_needed_and_the_field_of_each_is_private",
        a_number_is_refused_where_a_point_or_a_span_is_needed_and_the_field_of_each_is_private,
    ),
    (
        "a_point_and_a_span_give_a_point_or_none_and_two_points_give_a_span_or_none",
        a_point_and_a_span_give_a_point_or_none_and_two_points_give_a_span_or_none,
    ),
    (
        "a_point_is_compared_with_a_point_and_a_span_with_a_span_and_a_second_is_a_thousand_milliseconds",
        a_point_is_compared_with_a_point_and_a_span_with_a_span_and_a_second_is_a_thousand_milliseconds,
    ),
    (
        "module_qualified_time_and_fs_work_and_std_instant_is_refused",
        module_qualified_time_and_fs_work_and_std_instant_is_refused,
    ),
    (
        "time_units_and_unit_typed_duration_helpers",
        time_units_and_unit_typed_duration_helpers,
    ),
    (
        "instant_from_ms_and_instant_clamped_handle_valid_and_out_of_range_ints",
        instant_from_ms_and_instant_clamped_handle_valid_and_out_of_range_ints,
    ),
];

fn errors(source: &str) -> Vec<Error> {
    check(source.as_bytes()).err().unwrap_or_default()
}

fn outcome(source: &str) -> Outcome {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    scalar::run(&program)
}

/// The place of the first `needle` at or after `from`.
fn place(source: &str, from: &str, needle: &str) -> Pos {
    let at = source.find(from).unwrap() + source[source.find(from).unwrap()..].find(needle).unwrap();
    Pos {
        line: source[..at].matches('\n').count() + 1,
        col: at - source[..at].rfind('\n').map_or(0, |n| n + 1) + 1,
    }
}

/// A program whose `main` holds `line`, with the time of the library in reach.
fn program(line: &str) -> String {
    format!(
        "use std.time (Time, after, between, ms, now, sleep, until)\n\n\
         fn main() <Time, Alloc> {{\n  a = now()\n  d = ms(5)\n  {line}\n}}\n"
    )
}

/// Each wrong line, the text of it that is the wrong part, and a word the
/// message holds.
const WRONG: &[(&str, &str, &str)] = &[
    ("sleep(now())", "now()", "Instant"),
    ("x = a + a", "a + a", "Add"),
    ("x = a - a", "a - a", "Sub"),
    ("x = d + a", "d + a", "Add"),
    ("x = a < d", "d\n", "Duration"),
    ("x = a == d", "d\n", "Duration"),
    ("x = d + d", "d + d", "Add"),
    ("x = between(a, d)", "d)", "Instant"),
    ("x = after(d, a)", "d, a)", "Duration"),
];

fn a_wrong_use_of_a_point_or_a_span_is_refused_where_it_is_written_and_says_what_is_wrong() {
    generate::check(
        9201,
        (WRONG.len() * 2) as u64,
        |g: &mut Gen| *g.pick(WRONG),
        |(line, wrong, word)| {
            let source = program(line);
            let said = errors(&source);
            let at = place(&source, line, wrong);
            assert!(
                said.iter().any(|e| e.message.contains(word) && e.pos.line == at.line),
                "{said:?} for\n{source}"
            );
        },
    );
}

fn a_number_is_refused_where_a_point_or_a_span_is_needed_and_the_field_of_each_is_private() {
    let lines = ["sleep(5)", "x = ms(a)", "x = a < 5", "x = d.ms", "x = a.ms", "x = Duration(ms: 5)", "x = Instant(ms: 5)"];
    for line in lines {
        let source = program(line);
        let said = errors(&source);
        let at = place(&source, line, line);
        assert!(said.iter().any(|e| e.pos.line == at.line), "{said:?} for\n{source}");
    }
    let private = errors(&program("x = d.ms"));
    assert!(private.iter().any(|e| e.message.contains("private")), "{private:?}");
}

fn a_point_and_a_span_give_a_point_or_none_and_two_points_give_a_span_or_none() {
    let spans = |g: &mut Gen| (g.below(1000), g.below(1000));
    generate::check(9202, 8, spans, |(x, y)| {
        let (early, late) = (x.min(y), x.max(y));
        // `until` is the span left to a deadline, and none once it has passed.
        let left = if y > x { y - x } else { 0 };
        let between = if late > early { format!(".some(ms({}))", late - early) } else { ".some(ms(0))".to_string() };
        let source = format!(
            "use std.console (Console, print)\nuse std.time (after, between, instant, ms, until)\n\n\
             fn main() <Console, Alloc> {{\n  a = instant({early})\n  b = instant({late})\n  \
             print(\"{{between(a, b) == {between}}} {{between(b, a) == .none}} {{after(a, ms({late})) == .some(instant({sum}))}} {{until(instant({y}), instant({x})) == ms({left})}}\")\n}}\n",
            sum = early + late,
        );
        let said = String::from_utf8(outcome(&source).stdout).unwrap();
        // Two equal points are in order both ways, so the second is no `.none` there.
        let reversed = if early == late { "false" } else { "true" };
        assert_eq!(said, format!("true {reversed} true true\n"), "for\n{source}");
    });
}

fn a_point_is_compared_with_a_point_and_a_span_with_a_span_and_a_second_is_a_thousand_milliseconds() {
    let source = "use std.console (Console, print)\nuse std.time (instant, ms, seconds)\n\n\
                  fn main() <Console, Alloc> {\n  \
                  print(\"{instant(1) < instant(2)} {instant(2) <= instant(2)} {ms(1000) == seconds(1)} {ms(999) < seconds(1)}\")\n}\n";
    let said = String::from_utf8(outcome(source).stdout).unwrap();
    assert_eq!(said, "true true true true\n");
}

fn module_qualified_time_and_fs_work_and_std_instant_is_refused() {
    let source = r#"use std.console (Console, print)
use std (fs, time)

fn check_time(a: time.Instant, span: time.Duration) -> Nat {
  end = match time.after(a, span) {
    .some(p) { time.since_1970(p) }
    .none { 0 }
  }
  end + time.milliseconds(time.until(time.instant(50), a))
}

fn read_missing() -> Result[List[Byte], fs.Error] <Alloc> {
  with fs.memory([fs.MemoryFile(path: "a.txt", bytes: [65])])
  fs.read_all("missing.txt")
}

fn main() <Console, Alloc> {
  total = check_time(time.instant(10), time.ms(5))
  err = match read_missing() {
    .ok(_) { "ok" }
    .err(e) { "{e}" }
  }
  print("{total} {err}")
}
"#;
    let said = String::from_utf8(outcome(source).stdout).unwrap();
    assert_eq!(said, "55 missing.txt: no such file\n");

    let refused = errors("use std.instant (ms)\n\nfn main() {\n  _ = ms(1)\n}\n");
    assert!(refused.iter().any(|e| e.message.contains("std.instant")), "{refused:?}");
}

fn time_units_and_unit_typed_duration_helpers() {
    let source = r#"use std.console (Console, print)
use std.int (wrapping_add)
use std.time (
  Duration, Time, after, as_ms, between, duration, duration_hr, duration_min,
  duration_s, hr, instant, milliseconds, min, ms, s, seconds, sleep
)

fn pause() <Time> {
  sleep(duration(250ms))
  sleep(duration(Convert.convert(5s)))
  sleep(duration_min(1min))
  sleep(duration_hr(1hr))
}

fn main() <Console, Alloc> {
  // Exact rational scaling across ms, s, min, hr.
  five_s_as_ms: Int<ms> = Convert.convert(5s)
  one_min_as_ms: Int<ms> = Convert.convert(1min)
  one_hr_as_ms: Int<ms> = Convert.convert(1hr)
  one_hr_as_s: Int<s> = Convert.convert(1hr)
  print("{five_s_as_ms} {one_min_as_ms} {one_hr_as_ms} {one_hr_as_s}")

  // Both `ms(n)` function and `250ms` unit literal work together via `use std.time (ms)`.
  d_fn = ms(250)
  d_unit = duration(250ms)
  d_s = duration_s(5s)
  d_sec = seconds(5)
  d_min = duration_min(1min)
  d_hr = duration_hr(1hr)
  same_250 = d_fn == d_unit
  same_5s = d_s == d_sec
  back_ms = as_ms(d_unit) == 250ms
  raw_ms = milliseconds(d_min)
  raw_hr = milliseconds(d_hr)
  print("{same_250} {same_5s} {back_ms} {raw_ms} {raw_hr}")

  // Interoperability with `after` and `between`.
  t0 = instant(1000)
  t1 = match after(t0, duration(250ms)) {
    .some(p) { p }
    .none { t0 }
  }
  gap = match between(t0, t1) {
    .some(d) { milliseconds(d) }
    .none { 0 }
  }
  print("{gap}")

  // Interoperability with `sleep` under a `Time` handler.
  mut slept: u64 = 0
  Time(
    now: { instant(0) },
    sleep: fn(d: Duration) { slept = wrapping_add(slept, milliseconds(d)) },
    body: { pause() },
  )
  print("{slept}")
}
"#;
    let said = String::from_utf8(outcome(source).stdout).unwrap();
    assert_eq!(
        said,
        "5000 60000 3600000 3600\ntrue true true 60000 3600000\n250\n3665250\n"
    );

    // Bare numbers and mismatched units are refused.
    for bad in [
        "use std.time (duration)\n\nfn main() {\n  _ = duration(250)\n}\n",
        "use std.time (duration, s)\n\nfn main() {\n  _ = duration(5s)\n}\n",
        "use std.time (duration_s, ms)\n\nfn main() {\n  _ = duration_s(250ms)\n}\n",
        "use std.time (ms, s)\n\nfn wrong(t: Int<ms>) -> Int<s> {\n  Convert.convert(t)\n}\n\nfn main() {\n  _ = wrong(500ms)\n}\n",
    ] {
        let refused = errors(bad);
        assert!(!refused.is_empty(), "expected error for:\n{bad}");
    }
}

fn instant_from_ms_and_instant_clamped_handle_valid_and_out_of_range_ints() {
    let source = r#"use std.console (Console, print)
use std.time (Instant, instant, instant_clamped, instant_from_ms, since_1970)

fn show_opt(o: Option[Instant]) -> str <Alloc> {
  match o {
    .some(at) { "{since_1970(at)}" }
    .none { "none" }
  }
}

fn main() <Console, Alloc> {
  epoch: Int = 1735689600000
  max_valid: Int = 4611686018427387903
  overflow: Int = 4611686018427387904
  min_i64: Int = -9223372036854775807 - 1
  max_i64: Int = 9223372036854775807

  print("{show_opt(instant_from_ms(0))} {show_opt(instant_from_ms(epoch))} {show_opt(instant_from_ms(max_valid))}")
  print("{show_opt(instant_from_ms(-1))} {show_opt(instant_from_ms(min_i64))} {show_opt(instant_from_ms(overflow))} {show_opt(instant_from_ms(max_i64))}")
  print("{since_1970(instant_clamped(0))} {since_1970(instant_clamped(epoch))} {since_1970(instant_clamped(max_valid))}")
  print("{since_1970(instant_clamped(-1))} {since_1970(instant_clamped(min_i64))} {since_1970(instant_clamped(overflow))} {since_1970(instant_clamped(max_i64))}")
  print("{instant_from_ms(epoch) == .some(instant(1735689600000))} {instant_clamped(epoch) == instant(1735689600000)}")
}
"#;
    let said = String::from_utf8(outcome(source).stdout).unwrap();
    assert_eq!(
        said,
        "0 1735689600000 4611686018427387903\n\
         none none none none\n\
         0 1735689600000 4611686018427387903\n\
         0 0 4611686018427387903 4611686018427387903\n\
         true true\n"
    );
}
