---
type: specification
title: Time
description: std.time, with the Time effect, Instant, Duration, range-typed civil dates and times, and embedded IANA time zones with explicit DST resolution.
status: partial
built:
  - "`std.time`: `Instant` and `Duration`, each with a private field of `0..4611686018427387904` milliseconds; `ms`, `seconds`, `instant`, `instant_from_ms`, `instant_clamped`, `milliseconds`, and `since_1970`; `after`, `between`, `until`, and `elapsed_ms`; and the comparison of two of one type"
  - "`std.time` exports time units `ms`, `s` (`1000 ms`), `min` (`60 s`), and `hr` (`60 min`), and unit-typed duration helpers `duration`, `duration_s`, `duration_min`, `duration_hr`, and `as_ms`"
  - "`std.time` declares `Time`, with `now` and `sleep` as the page shows them"
  - "`std.time`: `CivilDate`, `CivilTime`, `Weekday`, `DateError`, `UnknownTimeZone`, `TimeZone`, `ZonedDateTime`, and `Resolve`; `is_leap_year`, `days_in_month`, `civil_date`, `civil_time`, `weekday_of`, `add_days`, `add_months`, `start_of_week`, `start_of_month`, `parse_date`, `format_date`, `format_rfc3339_utc`, `parse_rfc3339_utc`, `utc`, `zone`, `in_zone`, and `to_instant` — all pure (zero OS or effect dependencies) with embedded IANA rules"
  - "`now`, `sleep`, `x509.Certificate.not_before` and `not_after`, `wait_for_time`, `wait_to_read_by`, `wait_to_write_by`, `test_ready_by`, and `time_left` use `Instant` and `Duration`"
  - "on Linux and macOS, on x86-64 and arm64, the system answers both: `now` gives the `Instant` of the system's clock, and `sleep` blocks for at least the `Duration` it is given where no group of tasks is in force; a handler answers both on every target"
  - "`sleep` in a task of a group, which no scheduler is in force of, suspends the task for the duration and runs the others meanwhile, so two tasks that sleep 300 and 100 milliseconds wake in that order and the program takes about 300, and a thousand tasks that each sleep wake once each; the group waits in `epoll` or `kqueue` with the timeout of the nearest time, and under `test_scheduler` the time of the test goes forward to the nearest time when no task can run, so a thousand sleeps of a test take no time"
  - "not built: `between` with `requires earlier <= later`, giving a `Duration`, which the `Option` form stands for until it is built; Windows; a `sleep` that a cancelled task ends; the claims of `std.jwt`, which has no code yet; and the `Wait.time` and `limit` of `std.task`, and the sums of the name lookup of `std.net`, which are the milliseconds of the library's own scheduler and lookup and not times that a program holds"
---

# Time

The module `std.time` declares the `Time` [effect](../language/effect-declarations.md) and the two types that every time of the library is: `Instant`, a point in time as milliseconds since the start of 1970, and `Duration`, a span of time as milliseconds. They are two types and not two numbers, so a point is never waited for, a span is never read from the clock, and a number of seconds is never used as a number of milliseconds.

```
pub struct Instant {
  ms: 0..4611686018427387904
}

pub struct Duration {
  ms: 0..4611686018427387904
}

effect Time {
  fn now() -> Instant
  fn sleep(span: Duration)
}
```

The field of `Instant` and `Duration` is private, as [Public and private](../language/pub.md) says: no other module reads it, assigns it, or builds the struct by calling its name. Each holds `0..2^62` milliseconds, which is about 146 million years, so that a point and a span added always fit a `u64` before they are checked, and which holds every time that a certificate or a clock can say.

| Operation | Does |
| --- | --- |
| `now` | Gives the clock's reading, as an `Instant` since the start of 1970 |
| `sleep` | Waits for the `Duration`, and then returns |

| Function | Gives |
| --- | --- |
| `ms(n)` | The `Duration` of `n` milliseconds, for `n` in `0..2^62` |
| `seconds(n)` | The `Duration` of `n` seconds, for `n` in `0..4611686018427387` |
| `duration(span)` | The `Duration` of `span` in `0..2^62<ms>` |
| `duration_s(span)` | The `Duration` of `span` in `0..4611686018427387<s>` |
| `duration_min(span)` | The `Duration` of `span` in `0..76861433640456<min>` |
| `duration_hr(span)` | The `Duration` of `span` in `0..1281023894007<hr>` |
| `as_ms(d)` | The milliseconds of a `Duration` as `0..2^62<ms>` |
| `instant(n)` | The `Instant` that is `n` milliseconds after the start of 1970, for `n` in `0..2^62` |
| `instant_from_ms(ms)` | `.some` of the `Instant` `ms` milliseconds after the start of 1970 for an `Int` in `0..2^62`, and `.none` outside that range |
| `instant_clamped(ms)` | The `Instant` `ms` milliseconds after the start of 1970 for an `Int`, clamped to `0..2^62` |
| `milliseconds(d)` | The milliseconds of a `Duration`, for what writes one down or hands one to the system |
| `since_1970(i)` | The milliseconds from the start of 1970 to an `Instant`, for the same |
| `after(at, span)` | `.some` of the `Instant` a `Duration` after `at`, and `.none` when that is past `2^62` milliseconds |
| `between(earlier, later)` | The `Duration` from `earlier` to `later`, which requires `earlier <= later` |
| `until(deadline, now)` | The `Duration` from `now` to `deadline`, and `ms(0)` once the deadline has passed, which is what it is for: the time left to wait |
| `elapsed_ms(start)` | The milliseconds elapsed from `start` to `now()`, and `0` when `now()` is before `start`, carrying `Time` |

```
use std.time (Duration, Time, between, ms, now, sleep)

fn how_long() -> Duration <Time, Alloc> {
  start = now()
  sleep(ms(250))
  later = now()
  if start <= later { between(start, later) } else { ms(0) }
}
```

`sleep(now())` is refused, as an `Instant` is where a `Duration` is needed, and so is `sleep(250)`, as a number is. `now() + now()` is refused, as an `Instant` has no `+`.

A subtraction that has no answer is refused and not a zero, so a later point taken from an earlier one is proven by the caller, with an `if` as here, with a [`check`](../language/check.md), or with a fact it already has, and is never a number that looks right. `until` is the one function that answers `ms(0)` for a deadline that has passed, as the time left to wait is none then.

- `sleep` suspends the task that calls it, as a wait for a file or the network does, so it does not hold up the other tasks. A task that is cancelled while it sleeps ends at once, as [Cancellation](../language/cancellation.md) says of any task that is waiting, and the rest of the `sleep` does not run.
- A function that calls `sleep` lists `Time`, as one that calls `now` does, and a function that lists no effect never waits for a time.
- A handler answers both operations, so a test gives the clock the readings it wants with `instant(n)` and a `sleep` that reads a span with `milliseconds(d)` and returns at once, with no wait.
- The first of a child that sleeps and a child that works is how a program gives up on work that takes too long, as [Cancellation](../language/cancellation.md#a-deadline) shows.

## Time units

`std.time` exports [units of measure](../language/units.md) for time with exact rational scaling:

```
pub unit ms
pub unit s = 1000 ms
pub unit min = 60 s
pub unit hr = 60 min
```

Units live in their own namespace, so `use std.time (ms)` brings both the `ms` unit (`250ms`, `0..1000<ms>`) and the `ms(n)` function into scope. `duration`, `duration_s`, `duration_min`, `duration_hr`, and `as_ms` bridge unit-typed spans and `Duration` with zero runtime overhead, and `Convert.convert` scales between `hr`, `min`, `s`, and `ms`:

```
use std.time (Time, duration, ms, s, sleep)

fn pause() <Time> {
  sleep(duration(250ms))
  sleep(duration(Convert.convert(5s)))
}
```

## There are no operators

An `Instant` and a `Duration` have no `+`, `-`, `*`, or `/`: each is refused with "there is no implementation", `Instant + Instant` among them. `after` and `between` are what add and subtract. `after` gives an `Option` because the answer may be past `2^62` milliseconds, and `between` requires `earlier <= later`, so it always has an answer.

`==`, `<`, and the rest compare two `Instant`s or two `Duration`s. An `Instant` compared with a `Duration`, or with a number, is refused, as two types meet in no comparison.

## Civil dates, times, and time zones

`std.time` also provides pure, range-typed Gregorian calendar types and embedded IANA time zone conversions with no OS `tzdata` or `<Time>`/`<Fs>` effect dependency, so they behave identically on native and WebAssembly targets. Programs that do not call `zone` pay zero binary size for the embedded IANA table through unreachable-item elimination.

```
pub struct CivilDate {
  pub year: 1970..10000
  pub month: 1..13
  pub day: 1..32
}

pub struct CivilTime {
  pub hour: 0..24
  pub minute: 0..60
  pub second: 0..60
}

pub enum Weekday {
  mon
  tue
  wed
  thu
  fri
  sat
  sun
}

pub struct ZonedDateTime {
  pub instant: Instant
  pub date: CivilDate
  pub time: CivilTime
  pub weekday: Weekday
  pub offset_minutes: -1080..1081
  pub zone: TimeZone
}

pub enum Resolve {
  unique: Instant
  ambiguous: (Instant, Instant)
  gap: Instant
}
```

`TimeZone` exposes its canonical `pub name: str` while keeping its offset and DST rule fields private, so valid zones are only obtained from `utc()` or `zone(name)`.

| Function | Gives |
| --- | --- |
| `is_leap_year(year)` | Whether `year` in `1970..10000` is a Gregorian leap year |
| `days_in_month(year, month)` | Exact number of days (`28..32`) in `month` of `year` |
| `civil_date(year, month, day)` | `Result[CivilDate, DateError]`, enforcing month lengths and leap years |
| `civil_time(hour, minute, second)` | `Result[CivilTime, DateError]`, enforcing `0..24`, `0..60`, `0..60` |
| `weekday_of(d)` | The `Weekday` of `d` |
| `add_days(d, n)` | `Result[CivilDate, DateError]` shifted by `n` days (`.err(.out_of_range)` outside `1970..10000`) |
| `add_months(d, months)` | `Result[CivilDate, DateError]` shifted by `months` (positive, zero, or negative), clamping `day` to `days_in_month` of the target month (`.err(.out_of_range)` outside `1970..10000`) |
| `start_of_week(d, first)` | `Result[CivilDate, DateError]` for the start of `d`'s week beginning on `first` |
| `start_of_month(d)` | The first day of `d`'s month |
| `parse_date(s)` | `Result[CivilDate, DateError]` parsed from `YYYY-MM-DD` |
| `format_date(d)` | `str <Alloc>` formatted as zero-padded `YYYY-MM-DD` |
| `format_rfc3339_utc(at)` | `str <Alloc>` formatted as UTC RFC 3339 `YYYY-MM-DDTHH:MM:SSZ` |
| `parse_rfc3339_utc(s)` | `Result[Instant, DateError]` parsed from UTC RFC 3339 (`YYYY-MM-DDTHH:MM:SS` with case-insensitive `T`/`t`, optional `.digits` fractional seconds truncated to milliseconds, and `Z`/`z`, `+00:00`, or `-00:00` suffix; rejects non-UTC offsets, trailing characters, and invalid calendar dates or times) |
| `utc()` | The UTC `TimeZone` (fixed offset `0`) |
| `zone(name)` | `Result[TimeZone, UnknownTimeZone]` from the embedded IANA table (including common aliases such as `US/Pacific` and `Etc/UTC`) |
| `in_zone(at, tz)` | The `ZonedDateTime` for `at` in `tz`, applying DST rules when active |
| `to_instant(date, time, tz)` | A `Resolve`: `.unique(at)` for normal local times, `.ambiguous((earlier, later))` for fall-back repeated hours, and `.gap(after)` for spring-forward skipped hours (giving the first valid instant after the gap) |

## What reads and writes a time

An `Instant` and a `Duration` are what these take and give:

- `now()` gives an `Instant` and `sleep(d)` takes a `Duration`.
- `not_before` and `not_after` of an x509 `Certificate` are `Instant`s, so `now() < c.not_after` is a comparison of two `Instant`s and is right.
- `wait_for_time`, `wait_to_read_by`, `wait_to_write_by`, and `test_ready_by` of [`std.task`](task.md) take a `Duration`, and `time_left(deadline, now)` takes two `Instant`s and gives a `Duration`.
