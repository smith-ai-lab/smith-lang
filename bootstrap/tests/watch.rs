//! `smith --watch` runs a command again each time a file it read changes, as
//! `command-line.md` and `project-tasks.md` say. The tests start the compiler's
//! executable, change files in a project of their own, and read what it
//! writes and what the program it started answers.
#![cfg(unix)]

use std::io::{Read, Write};
use std::net::{TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, ChildStdin, Command, ExitStatus, Stdio};
use std::time::{Duration, Instant};

use smith::target::Target;

use crate::Test;
use crate::cli::{folder, smith, stderr};
use crate::clock;
use crate::generate::{self, Gen};
use crate::ports;
use crate::targets;

pub const MACHINE: &[Test] = &[
    (
        "a_served_page_is_the_new_one_after_the_file_is_rewritten",
        a_served_page_is_the_new_one_after_the_file_is_rewritten,
    ),
    (
        "a_kept_connection_is_never_answered_by_the_run_before_a_save_and_that_run_ends_unkilled",
        a_kept_connection_is_never_answered_by_the_run_before_a_save_and_that_run_ends_unkilled,
    ),
    (
        "a_request_waiting_on_a_kept_connection_when_the_run_is_stopped_is_not_answered_by_it",
        a_request_waiting_on_a_kept_connection_when_the_run_is_stopped_is_not_answered_by_it,
    ),
    (
        "an_accepted_connection_still_reading_its_first_request_is_answered_whole_when_stopped",
        an_accepted_connection_still_reading_its_first_request_is_answered_whole_when_stopped,
    ),
    (
        "requests_sent_across_changes_are_answered_whole_by_the_old_program_or_the_new",
        requests_sent_across_changes_are_answered_whole_by_the_old_program_or_the_new,
    ),
    (
        "a_task_without_diverge_is_run_again_and_a_run_still_going_is_let_end",
        a_task_without_diverge_is_run_again_and_a_run_still_going_is_let_end,
    ),
    (
        "check_and_run_do_again_what_they_did_after_each_save",
        check_and_run_do_again_what_they_did_after_each_save,
    ),
    (
        "a_file_the_build_did_not_read_does_not_start_a_build",
        a_file_the_build_did_not_read_does_not_start_a_build,
    ),
    (
        "a_program_that_smith_watch_did_not_build_serves_and_never_writes_to_descriptor_3",
        a_program_that_smith_watch_did_not_build_serves_and_never_writes_to_descriptor_3,
    ),
    (
        "interrupting_smith_watch_ends_the_run_and_leaves_no_process",
        interrupting_smith_watch_ends_the_run_and_leaves_no_process,
    ),
];

/// How long a test waits for what `smith --watch` does before it fails.
const PATIENCE: Duration = Duration::from_secs(60);

/// Whether this machine runs the tests: it listens on sockets and starts
/// programs, and a fingerprint is made of the executables that are run, which
/// the program of `http_listen.rs` is for these.
fn runs_here() -> bool {
    Target::host().is_some() && !targets::fingerprinting()
}

/// The task that serves the page. It says that it started, so that a test sees
/// each run begin.
const SERVE: &str = "use main (main)\nuse std.console (Console, print)\nuse std.http (listen)\nuse std.net (Net)\nuse std.project (Package)\n\npackage = Package(name: \"site\")\n\npub fn serve(; port: 1..65536 = 8080) <Console, Net, Alloc, Diverge> {\n  print(\"started\")\n  with listen(port: port)\n  main()\n}\n";

/// A `main.smith` whose only route gives the text.
fn page(text: &str) -> String {
    format!(
        "use std.http (Http, Text, get, routes)\n\nfn index() -> Text {{\n  Text(text: \"{text}\")\n}}\n\npub fn main() <Http, Alloc> {{\n  with routes()\n  get(\"/\", index)\n}}\n"
    )
}

/// What a person breaks a page with: each is a file that does not build.
const BREAKS: [&str; 3] = [
    "fn index( {\n",
    "pub fn main() <Http, Alloc> {\n  nowhere()\n}\n",
    "pub fn main() <Http, Alloc> {\n  with routes()\n  get(\"/\", index)\n}\n",
];

/// A `smith --watch` that has been started, which is ended when the test ends,
/// however it ends.
struct Watch {
    child: Child,
    out: PathBuf,
    err: PathBuf,
    input: Option<ChildStdin>,
}

impl Watch {
    /// Starts `smith` with the words in `dir`, with what it writes in files.
    fn start(dir: &Path, words: &[&str], input: bool) -> Watch {
        let out = dir.join("watch.out");
        let err = dir.join("watch.err");
        let mut command = Command::new(env!("CARGO_BIN_EXE_smith"));
        command
            .args(words)
            .current_dir(dir)
            .env("TMPDIR", crate::scratch::for_programs())
            .stdout(std::fs::File::create(&out).unwrap())
            .stderr(std::fs::File::create(&err).unwrap())
            .stdin(if input { Stdio::piped() } else { Stdio::null() });
        let mut child = command.spawn().unwrap();
        let input = child.stdin.take();
        clock::progressed();
        Watch { child, out, err, input }
    }

    /// What the command and the program it runs wrote to standard output.
    fn said(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.out).unwrap_or_default()).into_owned()
    }

    /// What the command wrote to standard error.
    fn errors(&self) -> String {
        String::from_utf8_lossy(&std::fs::read(&self.err).unwrap_or_default()).into_owned()
    }

    /// How many times the command has said how long it took, with `--timings`.
    fn builds(&self) -> usize {
        self.errors().lines().filter(|l| l.starts_with("total ")).count()
    }

    /// Writes to the standard input of the program.
    fn type_line(&mut self) {
        let input = self.input.as_mut().expect("started with input");
        input.write_all(b"\n").unwrap();
        input.flush().unwrap();
    }

    /// Interrupts `smith --watch` as a terminal does, and says how it ended.
    fn interrupt(&mut self) -> ExitStatus {
        let sent = Command::new("kill").args(["-INT", &self.child.id().to_string()]).status().unwrap();
        assert!(sent.success());
        let end = Instant::now() + PATIENCE;
        loop {
            if let Some(status) = self.child.try_wait().unwrap() {
                clock::progressed();
                return status;
            }
            assert!(Instant::now() < end, "smith --watch did not end when it was interrupted");
            std::thread::sleep(Duration::from_millis(5));
        }
    }
}

impl Drop for Watch {
    fn drop(&mut self) {
        // Ending it as a terminal does ends the program it started too.
        let _ = Command::new("kill").args(["-TERM", &self.child.id().to_string()]).stderr(Stdio::null()).status();
        let end = Instant::now() + Duration::from_secs(5);
        while Instant::now() < end && self.child.try_wait().ok().flatten().is_none() {
            std::thread::sleep(Duration::from_millis(5));
        }
        let _ = self.child.kill();
        let _ = self.child.wait();
    }
}

/// Waits until `done` is true, and fails the test saying what it waited for.
fn wait_for(what: &str, done: impl FnMut() -> bool) {
    wait_for_within(PATIENCE, what, done);
}

fn wait_for_within(limit: Duration, what: &str, mut done: impl FnMut() -> bool) {
    let end = Instant::now() + limit;
    while !done() {
        clock::progressed();
        assert!(Instant::now() < end, "nothing came of: {what}");
        std::thread::sleep(Duration::from_millis(10));
    }
}

/// What a response said, which is whole: its head, and as many bytes of body as
/// `content-length` says.
#[derive(Debug)]
struct Answer {
    status: u16,
    body: String,
}

/// Asks the server at the port for `/`, as a client that closes the connection
/// does, and gives the response, or why there is none.
fn ask(port: u16) -> Result<Answer, String> {
    let mut stream = TcpStream::connect(("127.0.0.1", port)).map_err(|e| format!("not connected: {e}"))?;
    stream.set_read_timeout(Some(Duration::from_secs(30))).unwrap();
    stream
        .write_all(b"GET / HTTP/1.1\r\nhost: localhost\r\nconnection: close\r\n\r\n")
        .map_err(|e| format!("not written: {e}"))?;
    let mut bytes = Vec::new();
    stream.read_to_end(&mut bytes).map_err(|e| format!("not read: {e}"))?;
    let text = String::from_utf8(bytes).map_err(|e| format!("not text: {e}"))?;
    let (head, body) = text.split_once("\r\n\r\n").ok_or_else(|| format!("no head: {text:?}"))?;
    let status = head
        .strip_prefix("HTTP/1.1 ")
        .and_then(|rest| rest.get(..3))
        .and_then(|code| code.parse().ok())
        .ok_or_else(|| format!("no status: {head:?}"))?;
    let length: usize = head
        .lines()
        .find_map(|l| l.strip_prefix("content-length: "))
        .and_then(|n| n.parse().ok())
        .ok_or_else(|| format!("no length: {head:?}"))?;
    if body.len() != length {
        return Err(format!("a response of {} bytes of {length}: {text:?}", body.len()));
    }
    Ok(Answer { status, body: body.to_string() })
}

/// Asks for `/` on a connection that the client keeps for its next request, as a
/// browser does, and gives the response, or why there is none: the connection
/// was closed before the response was whole.
fn ask_kept(stream: &mut TcpStream) -> Result<Answer, String> {
    send_kept(stream, "/")?;
    answer_on(stream)
}

/// Sends a request for the path on a connection that the client keeps.
fn send_kept(stream: &mut TcpStream, path: &str) -> Result<(), String> {
    stream
        .write_all(format!("GET {path} HTTP/1.1\r\nhost: localhost\r\n\r\n").as_bytes())
        .map_err(|e| format!("not written: {e}"))
}

/// The next response on the connection, whole, or why there is none.
fn answer_on(stream: &mut TcpStream) -> Result<Answer, String> {
    let mut bytes = Vec::new();
    let mut chunk = [0u8; 4096];
    loop {
        if let Some(at) = bytes.windows(4).position(|w| w == b"\r\n\r\n") {
            let head = String::from_utf8_lossy(&bytes[..at]).into_owned();
            let length: usize = head
                .lines()
                .find_map(|l| l.strip_prefix("content-length: "))
                .and_then(|n| n.parse().ok())
                .ok_or_else(|| format!("no length: {head:?}"))?;
            if bytes.len() >= at + 4 + length {
                let status = head.get(9..12).and_then(|c| c.parse().ok()).ok_or_else(|| format!("no status: {head:?}"))?;
                let body = String::from_utf8_lossy(&bytes[at + 4..at + 4 + length]).into_owned();
                return Ok(Answer { status, body });
            }
        }
        match stream.read(&mut chunk) {
            Ok(0) => return Err(format!("closed after {} bytes", bytes.len())),
            Ok(n) => bytes.extend_from_slice(&chunk[..n]),
            Err(e) => return Err(format!("not read: {e}")),
        }
    }
}

/// A browser keeps its connection and sends its next request on it. The run
/// that a save stops closes the connection it keeps, which waits for no
/// request, and ends by itself, which `smith --watch` says it did by saying
/// nothing of killing it. So the next request on the connection, sent once the
/// next run has begun, is answered by no run before the save: the connection is
/// closed, and the client sends the request again on a new one, which the new
/// run answers.
fn a_kept_connection_is_never_answered_by_the_run_before_a_save_and_that_run_ends_unkilled() {
    if !runs_here() {
        return;
    }
    let (dir, port) = served("watch_kept", "before");
    let watch = Watch::start(&dir, &["--watch", "serve", "--port", &port.to_string()], false);
    until_it_says(port, "before");
    let mut kept = TcpStream::connect(("127.0.0.1", port)).unwrap();
    kept.set_read_timeout(Some(PATIENCE)).unwrap();
    let first = ask_kept(&mut kept).unwrap();
    assert_eq!(first.body, "before");
    std::fs::write(dir.join("main.smith"), page("after")).unwrap();
    wait_for("the second run to begin", || watch.said() == "started\nstarted\n");
    match ask_kept(&mut kept) {
        Ok(said) => assert_eq!(said.body, "after", "the kept connection was answered by the run before the save"),
        Err(_) => assert_eq!(ask(port).unwrap().body, "after"),
    }
    assert!(
        !watch.errors().contains("killed"),
        "the run before the save was killed: {}",
        watch.errors()
    );
}

/// A page that says `before`, and whose route at `/held` connects to `gate` and
/// reads from it until `smith --watch` tells the run to stop. Because `read` on
/// a watched run only gives `.closed` once the control socket is closed, the
/// route cannot answer until `old.stop()` has closed it, removing any race
/// between the build finishing and the run being told to stop. `/` does not
/// wait, since `listen` runs the routes for it once more after its listener is
/// closed.
fn held(gate: u16) -> String {
    format!(
        "use std.http (Http, Text, request, respond, send)\nuse std.net (Net, close, connect_to, read)\n\npub fn main() <Http, Net, Alloc> {{\n  if request().path == \"/held\" {{\n    match connect_to(\"127.0.0.1\", {gate}) {{\n      .ok(c) {{\n        _ = read(c, 1)\n        close(take c)\n      }}\n      .err(e) {{}}\n    }}\n    send(respond(Text(text: \"held\")))\n  }} else {{\n    send(respond(Text(text: \"before\")))\n  }}\n}}\n"
    )
}

/// A client sends its next request on a kept connection while the run is still
/// answering the one before, and the run is told to stop before it answers.
/// The run answers the request it read, and then reads the connection once
/// more, where the next request is waiting: the read gives `.closed`, since the
/// run was told to stop, and the request is answered by no run before the save.
fn a_request_waiting_on_a_kept_connection_when_the_run_is_stopped_is_not_answered_by_it() {
    if !runs_here() {
        return;
    }
    let gate = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    gate.set_nonblocking(true).unwrap();
    let gate_port = gate.local_addr().unwrap().port();
    let (dir, port) = served("watch_waiting", "unused");
    std::fs::write(dir.join("main.smith"), held(gate_port)).unwrap();
    let watch = Watch::start(&dir, &["--watch", "serve", "--port", &port.to_string()], false);
    let mut kept: Option<TcpStream> = None;
    wait_for("the run to listen", || {
        kept = TcpStream::connect(("127.0.0.1", port)).ok();
        kept.is_some()
    });
    let mut kept = kept.unwrap();
    kept.set_read_timeout(Some(PATIENCE)).unwrap();
    send_kept(&mut kept, "/held").unwrap();
    let mut gate_connection: Option<TcpStream> = None;
    wait_for("the route to be asked", || {
        gate_connection = gate.accept().ok().map(|(stream, _)| stream);
        gate_connection.is_some()
    });
    let _gate_connection = gate_connection.unwrap();
    // The next request waits on the connection while the run answers.
    send_kept(&mut kept, "/").unwrap();
    std::fs::write(dir.join("main.smith"), page("after")).unwrap();
    assert_eq!(answer_on(&mut kept).unwrap().body, "held");
    if let Ok(said) = answer_on(&mut kept) {
        assert_eq!(said.body, "after", "the waiting request was answered by the run before the save");
    }
    wait_for("the second run to begin", || watch.said() == "started\nstarted\n");
    assert_eq!(ask(port).unwrap().body, "after");
    assert!(!watch.errors().contains("killed"), "the run before the save was killed: {}", watch.errors());
}

/// A client opens a new connection and the run accepts it before the run is
/// told to stop, while the first request is still arriving. Because the
/// connection has not yet answered a request, it is not a kept connection: the
/// old run finishes reading and answering that first request whole, closes it,
/// and ends without being killed.
fn an_accepted_connection_still_reading_its_first_request_is_answered_whole_when_stopped() {
    if !runs_here() {
        return;
    }
    let gate = TcpListener::bind(("127.0.0.1", 0)).unwrap();
    gate.set_nonblocking(true).unwrap();
    let gate_port = gate.local_addr().unwrap().port();
    let (dir, port) = served("watch_first_request", "unused");
    std::fs::write(dir.join("main.smith"), held(gate_port)).unwrap();
    let watch = Watch::start(&dir, &["--watch", "serve", "--port", &port.to_string()], false);
    let mut held_client: Option<TcpStream> = None;
    wait_for("the run to listen", || {
        held_client = TcpStream::connect(("127.0.0.1", port)).ok();
        held_client.is_some()
    });
    let mut held_client = held_client.unwrap();
    held_client.set_read_timeout(Some(PATIENCE)).unwrap();
    send_kept(&mut held_client, "/held").unwrap();
    let mut gate_connection: Option<TcpStream> = None;
    wait_for("the route to be asked", || {
        gate_connection = gate.accept().ok().map(|(stream, _)| stream);
        gate_connection.is_some()
    });
    let _gate_connection = gate_connection.unwrap();
    // Open a new connection and send only part of its first request, then send
    // a complete request on a later connection so we know the old run has
    // already accepted `fresh` and is reading its first request.
    let mut fresh = TcpStream::connect(("127.0.0.1", port)).unwrap();
    fresh.set_read_timeout(Some(PATIENCE)).unwrap();
    fresh.write_all(b"GET / HTTP/1.1\r\n").unwrap();
    assert_eq!(ask(port).unwrap().body, "before");
    // Trigger a rebuild and wait until `/held` answers, which only happens once
    // `smith --watch` has closed the control socket of the old run.
    std::fs::write(dir.join("main.smith"), page("after")).unwrap();
    assert_eq!(answer_on(&mut held_client).unwrap().body, "held");
    // Finish the first request on `fresh`: the old run must still answer it
    // whole instead of resetting or closing the connection.
    fresh.write_all(b"host: localhost\r\nconnection: close\r\n\r\n").unwrap();
    assert_eq!(answer_on(&mut fresh).unwrap().body, "before");
    wait_for("the second run to begin", || watch.said() == "started\nstarted\n");
    assert_eq!(ask(port).unwrap().body, "after");
    assert!(!watch.errors().contains("killed"), "the run before the save was killed: {}", watch.errors());
}

/// How long a run that is told to stop has before `smith --watch` kills it,
/// which a swap of runs that goes right is far under.
const SWAP: Duration = Duration::from_secs(8);

/// A project that serves the page, and the port of its server.
fn served(name: &str, text: &str) -> (PathBuf, u16) {
    let dir = folder(name);
    std::fs::write(dir.join("project.smith"), SERVE).unwrap();
    std::fs::write(dir.join("main.smith"), page(text)).unwrap();
    (dir, ports::next())
}

/// Waits until the server answers with the text, as it does once it is built
/// and run.
fn until_it_says(port: u16, text: &str) {
    wait_for(&format!("the server to say {text}"), || {
        matches!(ask(port), Ok(a) if a.status == 200 && a.body == text)
    });
}

fn a_served_page_is_the_new_one_after_the_file_is_rewritten() {
    if !runs_here() {
        return;
    }
    let (dir, port) = served("watch_page", "one");
    let watch = Watch::start(&dir, &["--watch", "serve", "--port", &port.to_string()], false);
    until_it_says(port, "one");
    // The run before is told to stop and ends with no request to wake it, and
    // the next run begins.
    std::fs::write(dir.join("main.smith"), page("three")).unwrap();
    wait_for_within(SWAP, "the second run to begin", || watch.said() == "started\nstarted\n");
    std::fs::write(dir.join("main.smith"), page("two")).unwrap();
    wait_for_within(SWAP, "the server to say two", || matches!(ask(port), Ok(a) if a.body == "two"));
    // Once it says the new page it never says the old again.
    for _ in 0..20 {
        let said = ask(port).unwrap();
        assert_eq!(said.body, "two");
    }
}

/// One change made to the page.
#[derive(Debug, Clone)]
enum Change {
    /// The page says another text.
    Text,
    /// The page does not build, in one of the ways of `BREAKS`.
    Break(usize),
}

/// Replaces a watched file atomically so `smith --watch` never observes a
/// truncated empty file between `open(O_TRUNC)` and `write`.
fn rewrite(path: &Path, contents: impl AsRef<[u8]>) {
    let name = path.file_name().unwrap().to_string_lossy();
    let temp = path.with_file_name(format!(".{name}.tmp"));
    std::fs::write(&temp, contents).unwrap();
    std::fs::rename(&temp, path).unwrap();
}

fn requests_sent_across_changes_are_answered_whole_by_the_old_program_or_the_new() {
    if !runs_here() {
        return;
    }
    generate::check(
        9620,
        1,
        |g: &mut Gen| {
            let count = 2 + g.below(3);
            (0..count)
                .map(|_| if g.one_in(3) { Change::Break(g.below(BREAKS.len())) } else { Change::Text })
                .collect::<Vec<Change>>()
        },
        |changes| {
            let (dir, port) = served("watch_changes", "v0");
            let watch = Watch::start(&dir, &["--timings", "--watch", "serve", "--port", &port.to_string()], false);
            until_it_says(port, "v0");
            // The texts the server has been built to say, in the order they were.
            let mut built = vec!["v0".to_string()];
            let mut latest = 0;
            for (step, change) in changes.iter().enumerate() {
                let builds = watch.builds();
                let expected = match change {
                    Change::Text => {
                        let text = format!("v{}", step + 1);
                        rewrite(&dir.join("main.smith"), page(&text));
                        built.push(text.clone());
                        Some(text)
                    }
                    Change::Break(which) => {
                        rewrite(&dir.join("main.smith"), BREAKS[*which]);
                        None
                    }
                };
                // Requests are sent from the save until the build has finished
                // and the page, if it builds, is the one served, and then for
                // a while after. None is refused, reset, or cut short, and each
                // says a text that was built, never an older one than the last
                // it said.
                let mut after = 0;
                let mut done = false;
                let end = Instant::now() + PATIENCE;
                while !done || after < 10 {
                    clock::progressed();
                    std::thread::sleep(Duration::from_millis(2));
                    assert!(Instant::now() < end, "the change {step} {change:?} never took");
                    let said = ask(port).unwrap_or_else(|why| panic!("a request after the change {step}: {why}"));
                    assert_eq!(said.status, 200, "{said:?}");
                    let at = built
                        .iter()
                        .position(|t| *t == said.body)
                        .unwrap_or_else(|| panic!("a text that was never built: {said:?} of {built:?}"));
                    assert!(at >= latest, "{said:?} is older than the page said before, {built:?}");
                    latest = at;
                    done = watch.builds() > builds && expected.as_ref().is_none_or(|t| *t == said.body);
                    if done {
                        after += 1;
                    }
                }
                if expected.is_none() {
                    // What the command printed is what `smith build serve` prints.
                    let printed = smith(&dir, &["build", "serve"]);
                    assert!(!printed.status.success());
                    let message = stderr(&printed);
                    assert!(!message.is_empty());
                    assert!(
                        watch.errors().contains(message.trim_end()),
                        "the errors of the build, {message:?}, are not in {:?}",
                        watch.errors()
                    );
                }
            }
            // The last page that built is the one that is served.
            assert_eq!(ask(port).unwrap().body, *built.last().unwrap());
        },
    );
}

/// A task that writes a line when it starts, reads a line, and writes another.
fn waiting(text: &str) -> String {
    format!(
        "use std.console (Console, input, print)\n\npub fn main() <Console, Alloc> {{\n  print(\"begin {text}\")\n  _ = input()\n  print(\"end {text}\")\n}}\n"
    )
}

fn a_task_without_diverge_is_run_again_and_a_run_still_going_is_let_end() {
    if !runs_here() {
        return;
    }
    let dir = folder("watch_task");
    let project = "use main (main)\nuse std.console (Console)\n\npub fn tick() <Console, Alloc> {\n  main()\n}\n";
    std::fs::write(dir.join("project.smith"), project).unwrap();
    std::fs::write(dir.join("main.smith"), waiting("v1")).unwrap();
    let mut watch = Watch::start(&dir, &["--timings", "--watch", "tick"], true);
    wait_for("the first run to begin", || watch.said().contains("begin v1"));
    // A change while the run is going is built, and the run is let end.
    std::fs::write(dir.join("main.smith"), waiting("v2")).unwrap();
    wait_for("the change to be built", || watch.builds() == 2);
    std::thread::sleep(Duration::from_millis(300));
    assert_eq!(watch.said(), "begin v1\n", "the run before was ended or another was started");
    watch.type_line();
    wait_for("the second run to begin", || watch.said().contains("begin v2"));
    assert_eq!(watch.said(), "begin v1\nend v1\nbegin v2\n");
    // Another change after it ended is run again.
    watch.type_line();
    wait_for("the second run to end", || watch.said().ends_with("end v2\n"));
    std::fs::write(dir.join("main.smith"), waiting("v3")).unwrap();
    wait_for("the third run to begin", || watch.said().ends_with("begin v3\n"));
    assert_eq!(watch.said(), "begin v1\nend v1\nbegin v2\nend v2\nbegin v3\n");
}

fn check_and_run_do_again_what_they_did_after_each_save() {
    if !runs_here() {
        return;
    }
    let dir = folder("watch_commands");
    let hello = |who: &str| format!("use std.console (Console, print)\n\nfn main() <Console> {{\n  print(\"hello {who}\")\n}}\n");
    std::fs::write(dir.join("hello.smith"), hello("one")).unwrap();
    let running = Watch::start(&dir, &["--watch", "run", "hello.smith"], false);
    wait_for("the first run", || running.said() == "hello one\n");
    std::fs::write(dir.join("hello.smith"), hello("two")).unwrap();
    wait_for("the second run", || running.said() == "hello one\nhello two\n");

    // The report of `check` is the same each time it is made, and says what is
    // wrong with the file as it is.
    let checked = folder("watch_check");
    let broken = |name: &str| format!("use std.console (Console, print)\n\nfn main() <Console> {{\n  {name}()\n}}\n");
    std::fs::write(checked.join("main.smith"), broken("first_nowhere")).unwrap();
    let watch = Watch::start(&checked, &["--watch", "check"], false);
    wait_for("the first report", || watch.errors().contains("first_nowhere"));
    std::fs::write(checked.join("main.smith"), broken("second_nowhere")).unwrap();
    wait_for("the second report", || watch.errors().contains("second_nowhere"));
    let direct = smith(&checked, &["check"]);
    assert!(watch.errors().ends_with(&stderr(&direct)), "{:?} does not end as {:?}", watch.errors(), stderr(&direct));
}

fn a_file_the_build_did_not_read_does_not_start_a_build() {
    if !runs_here() {
        return;
    }
    let (dir, port) = served("watch_unread", "one");
    std::fs::write(dir.join("unused.smith"), "pub fn unused() -> u64 {\n  1\n}\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "a\n").unwrap();
    let watch = Watch::start(&dir, &["--timings", "--watch", "serve", "--port", &port.to_string()], false);
    until_it_says(port, "one");
    assert_eq!(watch.builds(), 1);
    std::fs::write(dir.join("unused.smith"), "pub fn unused() -> u64 {\n  2\n}\n").unwrap();
    std::fs::write(dir.join("notes.txt"), "b\n").unwrap();
    std::fs::write(dir.join("other.smith"), "pub fn other() -> u64 {\n  3\n}\n").unwrap();
    std::thread::sleep(Duration::from_millis(500));
    assert_eq!(watch.builds(), 1, "{}", watch.errors());
    assert_eq!(ask(port).unwrap().body, "one");
    // A file that was read does start one.
    std::fs::write(dir.join("project.smith"), format!("{SERVE}\n")).unwrap();
    wait_for("the build of a file that was read", || watch.builds() == 2);
}

fn interrupting_smith_watch_ends_the_run_and_leaves_no_process() {
    if !runs_here() {
        return;
    }
    let (dir, port) = served("watch_interrupt", "one");
    let mut watch = Watch::start(&dir, &["--watch", "serve", "--port", &port.to_string()], false);
    until_it_says(port, "one");
    // A second run is going, as after a change.
    std::fs::write(dir.join("main.smith"), page("two")).unwrap();
    until_it_says(port, "two");
    let status = watch.interrupt();
    assert!(!status.success(), "{status:?}");
    // Nothing holds the port: the run is gone, and so is the socket `smith
    // --watch` kept.
    assert!(TcpStream::connect(("127.0.0.1", port)).is_err(), "something still listens at the port");
}

/// A program that is started with descriptor 3 open, as a supervisor or a shell
/// can leave it, is a server that serves, and writes nothing to it, whether the
/// socket holds bytes or its other end is closed.
fn a_program_that_smith_watch_did_not_build_serves_and_never_writes_to_descriptor_3() {
    use std::os::fd::AsRawFd;
    use std::os::unix::net::UnixStream;
    use std::os::unix::process::CommandExt;
    unsafe extern "C" {
        fn dup2(from: i32, to: i32) -> i32;
    }
    if !runs_here() {
        return;
    }
    for (name, holds_bytes) in [("watch_fd_bytes", true), ("watch_fd_closed", false)] {
        let (dir, port) = served(name, "one");
        let built = smith(&dir, &["build", "serve"]);
        assert!(built.status.success(), "{}", stderr(&built));
        let (mine, theirs) = UnixStream::pair().unwrap();
        // The other end is kept with bytes in it, or is closed before the program
        // starts.
        let kept = if holds_bytes {
            (&mine).write_all(b"bytes that nobody reads").unwrap();
            Some(mine)
        } else {
            drop(mine);
            None
        };
        let from = theirs.as_raw_fd();
        let mut command = Command::new(dir.join("site"));
        command.args(["--port", &port.to_string()]).stdout(Stdio::null()).stderr(Stdio::null());
        // SAFETY: only `dup2` is called between the fork and the exec.
        unsafe {
            command.pre_exec(move || if dup2(from, 3) < 0 { Err(std::io::Error::last_os_error()) } else { Ok(()) });
        }
        let mut child = command.spawn().unwrap();
        drop(theirs);
        until_it_says(port, "one");
        for _ in 0..10 {
            assert_eq!(ask(port).unwrap().body, "one", "{name}");
        }
        if let Some(mine) = kept {
            mine.set_nonblocking(true).unwrap();
            let mut said = [0u8; 16];
            let read = (&mine).read(&mut said);
            assert!(
                matches!(&read, Err(e) if e.kind() == std::io::ErrorKind::WouldBlock),
                "{name}: the program wrote to descriptor 3: {read:?}"
            );
        }
        let _ = child.kill();
        let _ = child.wait();
    }
}
