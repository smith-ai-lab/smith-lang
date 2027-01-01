//! When a test hangs, and the processor time of a thread.
//!
//! A test starts a program only through `output_within`, which gives the
//! program the limit on the wall and fails the test when the program has not
//! ended by then.
//!
//! The run takes a test to hang only when nothing has ended for the whole of
//! the limit: not the test, and not a program it started through
//! `output_within`. A program that ends is progress, so a test that starts
//! many programs, each of which ends in time, never hangs however long
//! together they take.

use std::cell::RefCell;
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// When a test last made progress: it began, or a program it started began or
/// ended.
pub type Progress = Arc<Mutex<Instant>>;

thread_local! {
    static WATCHED: RefCell<Option<Progress>> = const { RefCell::new(None) };
}

/// Makes the calling thread's progress the one the run watches, until it is
/// called again.
pub fn watch(progress: Option<Progress>) {
    WATCHED.with(|w| *w.borrow_mut() = progress);
}

pub fn progressed() {
    WATCHED.with(|w| {
        if let Some(progress) = &*w.borrow() {
            *progress.lock().unwrap() = Instant::now();
        }
    });
}

/// The progress timestamp the run watches for the calling thread, if any.
pub fn current_progress() -> Option<Progress> {
    WATCHED.with(|w| w.borrow().clone())
}

/// The processor time the calling thread has used so far, which a busy
/// machine does not stretch as it does the wall. Where the machine gives none,
/// the time since the first call.
#[cfg(unix)]
pub fn thread_time() -> Duration {
    use std::ffi::{c_int, c_long};

    #[repr(C)]
    struct Timespec {
        seconds: c_long,
        nanoseconds: c_long,
    }
    #[cfg(target_os = "linux")]
    const THREAD_CPUTIME: c_int = 3;
    #[cfg(target_os = "macos")]
    const THREAD_CPUTIME: c_int = 16;
    unsafe extern "C" {
        fn clock_gettime(clock: c_int, into: *mut Timespec) -> c_int;
    }
    let mut now = Timespec {
        seconds: 0,
        nanoseconds: 0,
    };
    // SAFETY: `now` is a `timespec`, which is what the call fills in.
    let status = unsafe { clock_gettime(THREAD_CPUTIME, &mut now) };
    assert_eq!(status, 0, "the machine gives no processor time");
    Duration::new(now.seconds as u64, now.nanoseconds as u32)
}

#[cfg(not(unix))]
pub fn thread_time() -> Duration {
    use std::sync::OnceLock;
    use std::time::Instant;
    static FIRST: OnceLock<Instant> = OnceLock::new();
    FIRST.get_or_init(Instant::now).elapsed()
}

/// How long a test may go on the wall without anything ending, and how long a
/// command a test starts may take, before it is taken to never end. It is far
/// above what one that ends takes, even on a machine that is busy, which
/// stretches the wall.
const HANG: Duration = Duration::from_secs(10);

static HANG_MILLISECONDS: AtomicU64 = AtomicU64::new(HANG.as_millis() as u64);

/// How long a step of a test may take before the run says so. A test that
/// hangs then shows where the time went, which the failure alone
/// does not: the start of a program, its run, or the writing of its file.
const SLOW_STEP: Duration = Duration::from_millis(500);

/// Prints what took `since` until now, when it took more than `SLOW_STEP`.
pub fn say_if_slow(what: &str, since: Instant) {
    let took = since.elapsed();
    if took > SLOW_STEP {
        println!("slow: {what} took {} ms", took.as_millis());
    }
}

/// The limit, which the run's own tests make small with `--hang`.
pub fn hang() -> Duration {
    Duration::from_millis(HANG_MILLISECONDS.load(Ordering::Relaxed))
}

pub fn set_hang(limit: Duration) {
    HANG_MILLISECONDS.store(limit.as_millis() as u64, Ordering::Relaxed);
}

/// Runs the command and gives what it did, as `Command::output` does, except
/// that a command still running after the limit is killed, and the test
/// fails saying that the program never ends. So a program that does not end is
/// a failing test, and not a run that does not end. What the command writes
/// to standard error is given only when `with_stderr` is, and is dropped
/// otherwise, as a file for it costs a run on a machine where files are slow.
///
/// What the command writes goes to files and not to pipes, so that the test
/// reads nothing while it waits and needs no thread to do it.
pub fn output_within(
    command: &mut std::process::Command,
    with_stderr: bool,
) -> std::io::Result<std::process::Output> {
    run(command, None, hang(), with_stderr)
}

/// Like `output_within`, but with an explicit wall-clock `limit`. While waiting
/// on a command whose limit exceeds `hang()`, the test's hang watchdog is kept
/// alive so long debug compilations do not trip the shorter test-level limit.
pub fn output_within_limit(
    command: &mut std::process::Command,
    limit: Duration,
    with_stderr: bool,
) -> std::io::Result<std::process::Output> {
    run(command, None, limit, with_stderr)
}

/// `output_within` for a command that reads its standard input: the command
/// is given `input` as a file to read, so that the test writes to no pipe and
/// needs no thread, and a command that stops reading early blocks nothing.
pub fn output_within_given(
    command: &mut std::process::Command,
    input: &[u8],
    with_stderr: bool,
) -> std::io::Result<std::process::Output> {
    run(command, Some(input), hang(), with_stderr)
}

fn run(
    command: &mut std::process::Command,
    input: Option<&[u8]>,
    limit: Duration,
    with_stderr: bool,
) -> std::io::Result<std::process::Output> {
    use std::process::Stdio;
    let name = crate::scratch::path("out");
    let (out, err, inp) = (
        name.with_extension("out"),
        name.with_extension("err"),
        name.with_extension("in"),
    );
    // A script that makes a temporary folder with `mktemp` and does not remove
    // it makes it in the folder of the run, which goes when the run ends.
    command.env("TMPDIR", crate::scratch::for_programs());
    let begin = Instant::now();
    let mut last_heartbeat = begin;
    progressed();
    match input {
        Some(bytes) => {
            std::fs::write(&inp, bytes).unwrap();
            command.stdin(std::fs::File::open(&inp).unwrap());
        }
        None => {
            command.stdin(Stdio::null());
        }
    }
    command.stdout(std::fs::File::create(&out).unwrap());
    if with_stderr {
        command.stderr(std::fs::File::create(&err).unwrap());
    } else {
        command.stderr(Stdio::null());
    }
    let started = Instant::now();
    let mut attempts = 0u32;
    let spawned = loop {
        match command.spawn() {
            Err(e) if e.kind() == std::io::ErrorKind::ExecutableFileBusy && attempts < 50 => {
                attempts += 1;
                std::thread::sleep(Duration::from_millis(5));
            }
            other => break other,
        }
    };
    say_if_slow(&format!("starting {:?}", command.get_program()), started);
    let mut child = match spawned {
        Ok(child) => child,
        Err(e) => {
            if input.is_some() {
                std::fs::remove_file(&inp).unwrap();
            }
            std::fs::remove_file(&out).unwrap();
            if with_stderr {
                std::fs::remove_file(&err).unwrap();
            }
            return Err(e);
        }
    };
    let heartbeat = (hang() / 2)
        .min(Duration::from_secs(1))
        .max(Duration::from_millis(1));
    let status = loop {
        if let Some(status) = child.try_wait().unwrap() {
            break Some(status);
        }
        if begin.elapsed() > limit {
            child.kill().unwrap();
            child.wait().unwrap();
            break None;
        }
        if limit > hang() && last_heartbeat.elapsed() >= heartbeat {
            progressed();
            last_heartbeat = Instant::now();
        }
        std::thread::sleep(Duration::from_millis(1));
    };
    progressed();
    say_if_slow(&format!("running {:?}", command.get_program()), begin);
    let output = status.map(|status| std::process::Output {
        status,
        stdout: std::fs::read(&out).unwrap(),
        stderr: if with_stderr {
            std::fs::read(&err).unwrap()
        } else {
            Vec::new()
        },
    });
    std::fs::remove_file(&out).unwrap();
    if input.is_some() {
        std::fs::remove_file(&inp).unwrap();
    }
    if with_stderr {
        std::fs::remove_file(&err).unwrap();
    }
    Ok(output.unwrap_or_else(|| {
        panic!(
            "the program never ends: it ran for more than {} ms",
            limit.as_millis()
        )
    }))
}
