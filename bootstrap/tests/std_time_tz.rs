//! `std.time`: `CivilDate`, `CivilTime`, `Weekday`, `TimeZone`, `ZonedDateTime`,
//! and `Resolve` with pure embedded IANA rules and explicit DST transitions.

use smith::scalar::{self, Outcome};
use smith::target::Target;
use smith::{compile, lower};

use crate::Test;

pub const ONCE: &[Test] = &[
    (
        "time_tz_civil_date_and_time_validation_leap_years_and_calendar_ops",
        time_tz_civil_date_and_time_validation_leap_years_and_calendar_ops,
    ),
    (
        "time_tz_in_zone_and_to_instant_across_iana_zones",
        time_tz_in_zone_and_to_instant_across_iana_zones,
    ),
    (
        "time_tz_dst_resolve_gap_ambiguous_and_unique",
        time_tz_dst_resolve_gap_ambiguous_and_unique,
    ),
    (
        "time_tz_unused_zone_table_has_zero_binary_overhead",
        time_tz_unused_zone_table_has_zero_binary_overhead,
    ),
    (
        "time_tz_compiles_for_all_targets",
        time_tz_compiles_for_all_targets,
    ),
];

fn run_stdout(source: &str) -> String {
    let program = lower(source.as_bytes()).unwrap_or_else(|e| panic!("{e:?} for\n{source}"));
    let out: Outcome = scalar::run(&program);
    String::from_utf8(out.stdout).expect("utf-8 stdout")
}

fn time_tz_civil_date_and_time_validation_leap_years_and_calendar_ops() {
    let source = r#"use std.console (Console, print)
use std.time (
  CivilDate, CivilTime, DateError, Weekday,
  add_days, civil_date, civil_time, days_in_month,
  format_date, is_leap_year, parse_date, start_of_month,
  start_of_week, weekday_of
)

fn is_ok_date(r: Result[CivilDate, DateError]) -> bool {
  match r {
    .ok(_) { true }
    .err(_) { false }
  }
}

fn is_ok_time(r: Result[CivilTime, DateError]) -> bool {
  match r {
    .ok(_) { true }
    .err(_) { false }
  }
}

fn err_tag(r: Result[CivilDate, DateError]) -> str {
  match r {
    .ok(_) { "ok" }
    .err(.invalid_year) { "year" }
    .err(.invalid_month) { "month" }
    .err(.invalid_day) { "day" }
    .err(.invalid_time) { "time" }
    .err(.invalid_format) { "format" }
    .err(.out_of_range) { "range" }
  }
}

fn wday(w: Weekday) -> str {
  match w {
    .mon { "mon" }
    .tue { "tue" }
    .wed { "wed" }
    .thu { "thu" }
    .fri { "fri" }
    .sat { "sat" }
    .sun { "sun" }
  }
}

fn fmt_res(r: Result[CivilDate, DateError]) -> str <Alloc> {
  match r {
    .ok(d) { format_date(d) }
    .err(_) { "err" }
  }
}

fn main() <Console, Alloc> {
  // Leap years & month lengths
  print("{is_leap_year(2000)} {is_leap_year(2024)} {is_leap_year(2100)} {is_leap_year(2026)}")
  print("{days_in_month(2000, 2)} {days_in_month(2100, 2)} {days_in_month(2026, 4)} {days_in_month(2026, 12)}")

  // Valid and invalid CivilDate
  print("{is_ok_date(civil_date(2000, 2, 29))} {is_ok_date(civil_date(2024, 2, 29))} {err_tag(civil_date(2100, 2, 29))} {err_tag(civil_date(2026, 2, 29))} {err_tag(civil_date(2026, 4, 31))} {err_tag(civil_date(1969, 12, 31))} {err_tag(civil_date(10000, 1, 1))} {err_tag(civil_date(2026, 13, 1))}")

  // Valid and invalid CivilTime
  print("{is_ok_time(civil_time(0, 0, 0))} {is_ok_time(civil_time(23, 59, 59))} {is_ok_time(civil_time(24, 0, 0))} {is_ok_time(civil_time(12, 60, 0))} {is_ok_time(civil_time(12, 0, 60))}")

  // parse_date / format_date round-trip and invalid formats
  print("{fmt_res(parse_date("1970-01-01"))} {fmt_res(parse_date("2000-02-29"))} {fmt_res(parse_date("2026-03-08"))} {fmt_res(parse_date("9999-12-31"))} {err_tag(parse_date("2026-3-8"))} {err_tag(parse_date("2026/03/08"))} {err_tag(parse_date("2026-02-29"))}")

  // add_days across leap year, negative, and out-of-range
  d_leap = CivilDate(year: 2024, month: 2, day: 28)
  d_nonleap = CivilDate(year: 2026, month: 2, day: 28)
  d_epoch = CivilDate(year: 1970, month: 1, day: 1)
  print("{fmt_res(add_days(d_leap, 1))} {fmt_res(add_days(d_leap, 2))} {fmt_res(add_days(d_nonleap, 1))} {fmt_res(add_days(d_nonleap, -28))} {err_tag(add_days(d_epoch, -1))}")

  // weekday_of, start_of_week, start_of_month
  d_wed = CivilDate(year: 2026, month: 3, day: 11)
  print("{wday(weekday_of(d_epoch))} {wday(weekday_of(CivilDate(year: 2026, month: 3, day: 8)))} {wday(weekday_of(d_wed))} {format_date(start_of_month(d_wed))} {fmt_res(start_of_week(d_wed, .mon))} {fmt_res(start_of_week(d_wed, .sun))}")
}
"#;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "true true false false\n",
            "29 28 30 31\n",
            "true true day day day year year month\n",
            "true true false false false\n",
            "1970-01-01 2000-02-29 2026-03-08 9999-12-31 format format day\n",
            "2024-02-29 2024-03-01 2026-03-01 2026-01-31 range\n",
            "thu sun wed 2026-03-01 2026-03-09 2026-03-08\n",
        )
    );
}

fn time_tz_in_zone_and_to_instant_across_iana_zones() {
    let source = r#"use std.console (Console, print)
use std.time (
  CivilDate, CivilTime, Instant, Resolve, TimeZone,
  format_date, in_zone, instant, since_1970, to_instant, utc, zone
)

fn unwrap_zone(name: str) -> TimeZone {
  match zone(name) {
    .ok(tz) { tz }
    .err(_) { utc() }
  }
}

fn probe(name: str, y: 1970..10000, m: 1..13, d: 1..32, h: 0..24) -> str <Alloc> {
  tz = unwrap_zone(name)
  date = CivilDate(year: y, month: m, day: d)
  time = CivilTime(hour: h, minute: 0, second: 0)
  match to_instant(date, time, tz) {
    .unique(at) {
      z = in_zone(at, tz)
      u = in_zone(at, utc())
      "{z.zone.name} {format_date(z.date)} {z.time.hour} {z.offset_minutes} utc={format_date(u.date)}:{u.time.hour}"
    }
    .ambiguous(_) { "ambiguous" }
    .gap(_) { "gap" }
  }
}

fn main() <Console, Alloc> {
  // UTC and aliases
  print("{probe("UTC", 2026, 6, 15, 12)}")
  print("{probe("US/Pacific", 2026, 1, 15, 12)}")
  print("{probe("America/Los_Angeles", 2026, 7, 15, 12)}")
  print("{probe("America/New_York", 2026, 1, 15, 12)}")
  print("{probe("America/New_York", 2026, 7, 15, 12)}")
  print("{probe("Europe/London", 2026, 1, 15, 12)}")
  print("{probe("Europe/London", 2026, 7, 15, 12)}")
  print("{probe("Asia/Tokyo", 2026, 1, 15, 12)}")
  print("{probe("Asia/Tokyo", 2026, 7, 15, 12)}")
  print("{probe("Asia/Kolkata", 2026, 7, 15, 12)}")
  // Southern hemisphere DST (Australia/Sydney: AEDT +660 in Jan, AEST +600 in Jul)
  print("{probe("Australia/Sydney", 2026, 1, 15, 12)}")
  print("{probe("Australia/Sydney", 2026, 7, 15, 12)}")

  // Unknown timezone
  unknown = match zone("Mars/Olympus_Mons") {
    .ok(_) { "ok" }
    .err(e) { "err:{e.name}" }
  }
  print("{unknown}")

  // Direct Instant -> in_zone check: 1970-01-01T00:00:00Z in Asia/Kolkata (+05:30)
  k = in_zone(instant(0), unwrap_zone("Asia/Kolkata"))
  print("{format_date(k.date)} {k.time.hour}:{k.time.minute} {k.offset_minutes}")
}
"#;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "UTC 2026-06-15 12 0 utc=2026-06-15:12\n",
            "America/Los_Angeles 2026-01-15 12 -480 utc=2026-01-15:20\n",
            "America/Los_Angeles 2026-07-15 12 -420 utc=2026-07-15:19\n",
            "America/New_York 2026-01-15 12 -300 utc=2026-01-15:17\n",
            "America/New_York 2026-07-15 12 -240 utc=2026-07-15:16\n",
            "Europe/London 2026-01-15 12 0 utc=2026-01-15:12\n",
            "Europe/London 2026-07-15 12 60 utc=2026-07-15:11\n",
            "Asia/Tokyo 2026-01-15 12 540 utc=2026-01-15:3\n",
            "Asia/Tokyo 2026-07-15 12 540 utc=2026-07-15:3\n",
            "Asia/Kolkata 2026-07-15 12 330 utc=2026-07-15:6\n",
            "Australia/Sydney 2026-01-15 12 660 utc=2026-01-15:1\n",
            "Australia/Sydney 2026-07-15 12 600 utc=2026-07-15:2\n",
            "err:Mars/Olympus_Mons\n",
            "1970-01-01 5:30 330\n",
        )
    );
}

fn time_tz_dst_resolve_gap_ambiguous_and_unique() {
    let source = r#"use std.console (Console, print)
use std.time (
  CivilDate, CivilTime, Resolve, TimeZone,
  format_date, in_zone, since_1970, to_instant, utc, zone
)

fn unwrap_zone(name: str) -> TimeZone {
  match zone(name) {
    .ok(tz) { tz }
    .err(_) { utc() }
  }
}

fn main() <Console, Alloc> {
  la = unwrap_zone("America/Los_Angeles")

  // 1. Spring-forward gap: 2026-03-08 02:30:00 in America/Los_Angeles
  gap_res = match to_instant(CivilDate(year: 2026, month: 3, day: 8), CivilTime(hour: 2, minute: 30, second: 0), la) {
    .gap(at) {
      z = in_zone(at, la)
      "gap {format_date(z.date)} {z.time.hour}:{z.time.minute}:{z.time.second} {z.offset_minutes}"
    }
    .unique(_) { "unique" }
    .ambiguous(_) { "ambiguous" }
  }
  print("{gap_res}")

  // 2. Fall-back repeated hour: 2026-11-01 01:30:00 in America/Los_Angeles
  amb_res = match to_instant(CivilDate(year: 2026, month: 11, day: 1), CivilTime(hour: 1, minute: 30, second: 0), la) {
    .ambiguous((earlier, later)) {
      z1 = in_zone(earlier, la)
      z2 = in_zone(later, la)
      diff = since_1970(later) - since_1970(earlier)
      "amb {diff} {z1.time.hour}:{z1.time.minute}@{z1.offset_minutes} {z2.time.hour}:{z2.time.minute}@{z2.offset_minutes}"
    }
    .unique(_) { "unique" }
    .gap(_) { "gap" }
  }
  print("{amb_res}")

  // 3. Unique normal time: 2026-06-15 09:15:30 in America/Los_Angeles
  uniq_res = match to_instant(CivilDate(year: 2026, month: 6, day: 15), CivilTime(hour: 9, minute: 15, second: 30), la) {
    .unique(at) {
      z = in_zone(at, la)
      "uniq {format_date(z.date)} {z.time.hour}:{z.time.minute}:{z.time.second} {z.offset_minutes}"
    }
    .ambiguous(_) { "ambiguous" }
    .gap(_) { "gap" }
  }
  print("{uniq_res}")

  // 4. Southern hemisphere spring-forward gap & fall-back repeated hour (Australia/Sydney)
  syd = unwrap_zone("Australia/Sydney")
  syd_gap = match to_instant(CivilDate(year: 2026, month: 10, day: 4), CivilTime(hour: 2, minute: 30, second: 0), syd) {
    .gap(at) {
      z = in_zone(at, syd)
      "syd-gap {format_date(z.date)} {z.time.hour}:{z.time.minute} {z.offset_minutes}"
    }
    .unique(_) { "unique" }
    .ambiguous(_) { "ambiguous" }
  }
  print("{syd_gap}")

  syd_amb = match to_instant(CivilDate(year: 2026, month: 4, day: 5), CivilTime(hour: 2, minute: 30, second: 0), syd) {
    .ambiguous((earlier, later)) {
      z1 = in_zone(earlier, syd)
      z2 = in_zone(later, syd)
      diff = since_1970(later) - since_1970(earlier)
      "syd-amb {diff} {z1.offset_minutes} {z2.offset_minutes}"
    }
    .unique(_) { "unique" }
    .gap(_) { "gap" }
  }
  print("{syd_amb}")
}
"#;
    let out = run_stdout(source);
    assert_eq!(
        out,
        concat!(
            "gap 2026-03-08 3:0:0 -420\n",
            "amb 3600000 1:30@-420 1:30@-480\n",
            "uniq 2026-06-15 9:15:30 -420\n",
            "syd-gap 2026-10-04 3:0 660\n",
            "syd-amb 3600000 660 600\n",
        )
    );
}

fn time_tz_unused_zone_table_has_zero_binary_overhead() {
    let without_tz = r#"use std.console (Console, print)
use std.time (instant, ms, after, since_1970)

fn main() <Console, Alloc> {
  x = match after(instant(1000), ms(500)) {
    .some(p) { since_1970(p) }
    .none { 0 }
  }
  print("{x}")
}
"#;
    let with_tz = r#"use std.console (Console, print)
use std.time (in_zone, instant, zone)

fn main() <Console, Alloc> {
  match zone("America/Los_Angeles") {
    .ok(tz) {
      z = in_zone(instant(0), tz)
      print("{z.zone.name}")
    }
    .err(_) { print("err") }
  }
}
"#;
    let prog_without = lower(without_tz.as_bytes()).expect("without_tz lowers");
    let prog_with = lower(with_tz.as_bytes()).expect("with_tz lowers");

    let has_data = |prog: &scalar::Program, needle: &[u8]| {
        prog.data
            .iter()
            .any(|d| d.bytes.windows(needle.len()).any(|w| w == needle))
    };

    assert!(
        !has_data(&prog_without, b"America/Los_Angeles"),
        "program that never reaches `zone` must not pull IANA table into lowered data"
    );
    assert!(
        !has_data(&prog_without, b"Europe/London"),
        "program that never reaches `zone` must not pull Europe/London into lowered data"
    );
    assert!(
        !has_data(&prog_without, b"Asia/Tokyo"),
        "program that never reaches `zone` must not pull Asia/Tokyo into lowered data"
    );
    assert!(
        has_data(&prog_with, b"America/Los_Angeles"),
        "program calling `zone` should include the IANA table"
    );
}

fn time_tz_compiles_for_all_targets() {
    let source = r#"use std.console (Console, print)
use std.time (CivilTime, format_date, in_zone, parse_date, to_instant, utc, zone)

fn main() <Console, Alloc> {
  tz = match zone("America/Los_Angeles") {
    .ok(z) { z }
    .err(_) { utc() }
  }
  match parse_date("2026-03-08") {
    .ok(d) {
      match to_instant(d, CivilTime(hour: 2, minute: 30, second: 0), tz) {
        .gap(at) {
          z = in_zone(at, tz)
          print("{format_date(z.date)} {z.time.hour} {z.offset_minutes}")
        }
        _ { print("unexpected") }
      }
    }
    .err(_) { print("bad date") }
  }
}
"#;
    let mut built = 0;
    for &target in Target::ALL {
        match compile(source.as_bytes(), target) {
            Ok(bytes) => {
                assert!(!bytes.is_empty(), "empty artifact for {target:?}");
                built += 1;
            }
            Err(errors) => {
                panic!("failed to compile pure std.time timezone program for {target:?}: {errors:?}");
            }
        }
    }
    assert!(built > 0, "expected at least one target in Target::ALL");
}
