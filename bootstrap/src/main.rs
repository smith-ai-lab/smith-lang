//! The `smith` command: `build`, `run`, `check`, `test`, and `new`, over the
//! compiler in `lib.rs`.

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::ffi::{OsStr, OsString};
use std::path::{Component, Path, PathBuf};
use std::process::ExitCode;

use smith::diag;
use smith::project;
use smith::target::Target;
use smith::timings::Timings;

mod fmt_cmd;
mod new;
#[cfg(unix)]
mod watch;

const USAGE: &str =
    "usage: smith [--timings] build [--target <target>] [--emit staticlib] [--symbol-prefix <name>] [--emit-abi-json] [-o <out>] [--map] [--emit-wit] [--check-wit <file>.wit] [<file>.smith | <file>.wasm | <task>]
       smith [--timings] <task> [--<flag> <value>...]
       smith [--timings] run [--target <target>] [<file>.smith | <file>.wasm [<word>...]]
       smith [--timings] check [<file>.smith | <dir>]
       smith [--timings] hole [<file>.smith]
       smith [--timings] test [<file>_test.smith | <dir>...] [--name <text>] [--seed <n>]
       smith fmt [--check] [<path>...]
       smith new [--web | --mcp | --native | --cli | --ml | --os] <dir>
       smith [--timings] --watch <command>
       smith --version";

/// The version a release was built as, set by the release workflow. A build
/// that is not a release has none.
const VERSION: &str = match option_env!("SMITH_VERSION") {
    Some(version) => version,
    None => "dev",
};

fn main() -> ExitCode {
    let args: Vec<OsString> = std::env::args_os().skip(1).collect();
    match command(&args) {
        Ok(code) => code,
        Err(message) => {
            eprintln!("{message}");
            ExitCode::FAILURE
        }
    }
}

/// What a `build` or `run` command line asks for.
struct Request {
    target: Target,
    entry: PathBuf,
    /// Optional explicit output executable path (`-o <out>`).
    output: Option<PathBuf>,
    /// Project root when `entry` was resolved relative to an enclosing `project.smith`.
    root: Option<PathBuf>,
    /// The task of `project.smith` the executable starts at, when a name that is
    /// not a file's was given.
    task: Option<String>,
    timings: bool,
    /// Whether `smith build` writes the map of the executable beside it.
    map: bool,
    /// Whether `--emit staticlib` was passed on `smith build`.
    emit_staticlib: bool,
    /// Optional C symbol prefix override (`--symbol-prefix <name>`) for `--emit staticlib`.
    symbol_prefix: Option<String>,
    /// Whether `--emit-abi-json` was passed on `smith build` (requires `--emit staticlib`).
    emit_abi_json: bool,
    /// Whether `--emit-wit` was explicitly passed on `smith build`.
    emit_wit: bool,
    /// Optional external host `.wit` contract path to verify against (`--check-wit`).
    check_wit: Option<PathBuf>,
    /// Whether `smith --watch` builds the executable to run it, which is the
    /// only executable that is built to keep a socket for its run.
    watched: bool,
    /// Optional path where `smith build` writes a machine-readable report for
    /// `std.project.build`.
    report: Option<PathBuf>,
    /// What follows the file's name in `smith run`, which are the words the
    /// program is started with.
    words: Vec<OsString>,
}

/// An argument of the compiler's own, which is text. The words a program is
/// started with are not, and are never read as text here.
fn text(arg: &OsStr) -> Result<&str, String> {
    arg.to_str().ok_or_else(|| {
        format!(
            "the argument `{}` is not valid UTF-8",
            arg.to_string_lossy()
        )
    })
}

/// The error for a flag of `smith` written after the command.
fn flag_of_smith(flag: &str, command: &str) -> String {
    format!("`{flag}` is a flag of `smith`, written before the command: smith {flag} {command}")
}

fn command(args: &[OsString]) -> Result<ExitCode, String> {
    // The flags of `smith` come right after `smith`, before the command.
    let mut timings = false;
    let mut watching = false;
    let mut args = args;
    while let Some((flag, rest)) = args.split_first() {
        let flag = text(flag)?;
        match flag {
            "--version" if rest.is_empty() && !timings => {
                println!("smith {VERSION}");
                return Ok(ExitCode::SUCCESS);
            }
            "--timings" if timings => return Err("`--timings` is given twice".to_string()),
            "--timings" => timings = true,
            "--watch" if watching => return Err("`--watch` is given twice".to_string()),
            "--watch" => watching = true,
            "--target" => {
                return Err(
                    "`--target` is a flag of `build` and `run`, written after the command: smith build --target <target>"
                        .to_string(),
                );
            }
            _ if flag.starts_with('-') => {
                return Err(format!(
                    "unknown flag `{flag}`; the flags of smith are --timings and --watch\n{USAGE}"
                ));
            }
            _ => break,
        }
        args = rest;
    }
    let Some((name, rest)) = args.split_first() else {
        return Err(USAGE.to_string());
    };
    let name = text(name)?;
    if watching {
        return watch_command(name, rest, timings);
    }
    match name {
        "build" => {
            if let Some(code) = try_build_workspace(rest, timings)? {
                return Ok(code);
            }
            let request = request(rest, false, timings)?;
            match build_with_beside(&request, &mut Vec::new()) {
                Ok((output, beside)) => {
                    if let Some(report) = &request.report {
                        let mut text =
                            format!("ok\n{}\n{}\n", request.target.name(), output.display());
                        for path in beside {
                            text.push_str(&format!("{}\n", path.display()));
                        }
                        std::fs::write(report, text)
                            .map_err(|e| format!("{}: {e}", report.display()))?;
                    }
                    Ok(ExitCode::SUCCESS)
                }
                Err(message) => {
                    if let Some(report) = &request.report {
                        std::fs::write(report, format!("err\n{message}\n"))
                            .map_err(|e| format!("{}: {e}\n{message}", report.display()))?;
                        return Ok(ExitCode::FAILURE);
                    }
                    Err(message)
                }
            }
        }
        "run" => {
            let mut request = request(rest, true, timings)?;
            if Target::host() != Some(request.target) {
                return Err(format!(
                    "smith run runs only programs for this machine, and {} is not its target",
                    request.target.name()
                ));
            }
            let temp_dir = TempDirGuard(create_temp_run_dir()?);
            let stem = request
                .entry
                .file_stem()
                .and_then(|s| s.to_str())
                .filter(|s| !s.is_empty())
                .unwrap_or("smith_run");
            request.output = Some(temp_dir.0.join(request.target.executable_name(stem)));
            let (executable, uses_gpu, uses_window) = build_with_runtime(&request)?;
            run_to_the_end(&executable, &request.words, uses_gpu, uses_window)
        }
        "check" => check(rest, timings),
        "hole" => hole(rest, timings),
        "test" => test(rest, timings),
        "fmt" => fmt_cmd::run(rest),
        "new" => new::run(rest),
        "vendor" | "find" | "deps" | "cost" => Err(format!("smith {name} is not supported yet")),
        task => run_task(task, rest, timings),
    }
}

/// Removes an ephemeral `smith run` temporary directory when dropped, even if
/// building or running fails or exits non-zero.
struct TempDirGuard(PathBuf);

impl Drop for TempDirGuard {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// Creates a unique temporary directory under `std::env::temp_dir()` for an
/// ephemeral `smith run` executable.
fn create_temp_run_dir() -> Result<PathBuf, String> {
    let base = std::env::temp_dir();
    let pid = std::process::id();
    let nanos = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    for attempt in 0..1000u32 {
        let dir = base.join(format!("smith-run-{pid}-{nanos}-{attempt}"));
        match std::fs::create_dir(&dir) {
            Ok(()) => return Ok(dir),
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(format!("{}: {e}", dir.display())),
        }
    }
    Err(format!(
        "{}: could not create temporary run directory",
        base.display()
    ))
}

fn parse_target(name: &str) -> Result<Target, String> {
    Target::from_name(name).ok_or_else(|| {
        let names: Vec<_> = Target::ALL.iter().map(|t| t.name()).collect();
        format!(
            "unknown target `{name}`; the targets are {}",
            names.join(", ")
        )
    })
}

/// The default target declared in the nearest `project.smith`, when set.
fn package_target(root: Option<&Path>) -> Result<Option<Target>, String> {
    let Some(root) = root else {
        return Ok(None);
    };
    let Ok(source) = std::fs::read_to_string(root.join("project.smith")) else {
        return Ok(None);
    };
    project::package_target(&source)
}

/// What a command line asks for. When `with_words`, every word after the
/// file's name is for the program and no flag is read among them.
fn request(args: &[OsString], with_words: bool, timings: bool) -> Result<Request, String> {
    let mut target_arg: Option<String> = None;
    let mut entry = None;
    let mut output = None;
    let mut task = None;
    let mut map = false;
    let mut emit_staticlib = false;
    let mut symbol_prefix = None;
    let mut emit_abi_json = false;
    let mut emit_wit = false;
    let mut check_wit = None;
    let mut report = None;
    let mut words = Vec::new();
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = text(arg)?;
        if arg == "--target" {
            let Some(name) = args.next() else {
                return Err("--target needs a target name".to_string());
            };
            target_arg = Some(text(name)?.to_string());
        } else if arg == "--emit" && !with_words {
            let Some(kind) = args.next() else {
                return Err("--emit needs an output kind (e.g. `staticlib`)".to_string());
            };
            let kind = text(kind)?;
            if kind == "staticlib" {
                emit_staticlib = true;
            } else {
                return Err(format!(
                    "unknown `--emit` kind `{kind}`; supported: staticlib"
                ));
            }
        } else if arg == "--symbol-prefix" && !with_words {
            let Some(prefix) = args.next() else {
                return Err("--symbol-prefix needs a symbol prefix name".to_string());
            };
            let prefix = text(prefix)?;
            if prefix.is_empty() {
                return Err("--symbol-prefix cannot be empty".to_string());
            }
            symbol_prefix = Some(prefix.to_string());
        } else if arg == "--emit-abi-json" && !with_words {
            emit_abi_json = true;
        } else if arg == "-o" && !with_words {
            let Some(path) = args.next() else {
                return Err("-o needs an output file path".to_string());
            };
            output = Some(PathBuf::from(text(path)?));
        } else if arg == "--report" && !with_words {
            let Some(path) = args.next() else {
                return Err("--report needs a file path".to_string());
            };
            report = Some(PathBuf::from(text(path)?));
        } else if arg == "--emit-wit" && !with_words {
            emit_wit = true;
        } else if arg == "--check-wit" && !with_words {
            let Some(path) = args.next() else {
                return Err("--check-wit needs a .wit file path".to_string());
            };
            check_wit = Some(PathBuf::from(text(path)?));
        } else if arg == "--timings" || arg == "--watch" {
            let command = if with_words { "run" } else { "build" };
            return Err(flag_of_smith(arg, command));
        } else if arg == "--map" && !with_words {
            map = true;
        } else if arg.starts_with("--") {
            return Err(format!("unknown flag `{arg}`\n{USAGE}"));
        } else if entry.is_some() || task.is_some() {
            return Err(format!("only one file can be built\n{USAGE}"));
        } else if !with_words && !arg.ends_with(".smith") && !arg.ends_with(".wasm") {
            task = Some(arg.to_string());
        } else {
            let is_wasm = arg.ends_with(".wasm");
            entry = Some(PathBuf::from(arg));
            if with_words {
                let rest: Vec<OsString> = args.by_ref().cloned().collect();
                words = if is_wasm && rest.first().and_then(|s| s.to_str()) == Some("--") {
                    rest[1..].to_vec()
                } else {
                    rest
                };
            }
        }
    }
    let host_target = || {
        Target::host().ok_or_else(|| {
            format!(
                "this machine, {}, is not a target; choose one with --target",
                Target::host_description()
            )
        })
    };
    let (entry, root) = match entry {
        Some(path) => {
            let project_root = find_root_from(&path);
            (path, project_root)
        }
        None => match find_root() {
            Some(root) => {
                let entry = if report.is_some()
                    || (!Path::new("main.smith").is_file() && root.join("main.smith").is_file())
                {
                    root.join("main.smith")
                } else {
                    PathBuf::from("main.smith")
                };
                (entry, Some(root))
            }
            None => (PathBuf::from("main.smith"), None),
        },
    };
    let is_wasm = entry.extension().is_some_and(|e| e == "wasm");
    let target = match target_arg.as_deref() {
        Some("host") if report.is_some() => host_target()?,
        Some(name) => parse_target(name)?,
        None => {
            let from_project = if task.is_none() && !is_wasm && !emit_staticlib {
                package_target(root.as_deref())?
            } else {
                None
            };
            match from_project {
                Some(target) => target,
                None => host_target()?,
            }
        }
    };
    if symbol_prefix.is_some() && !emit_staticlib {
        return Err("`--symbol-prefix` is only supported with `--emit staticlib`".to_string());
    }
    if emit_abi_json && !emit_staticlib {
        return Err("`--emit-abi-json` is only supported with `--emit staticlib`".to_string());
    }
    if emit_staticlib && task.is_some() {
        return Err("`--emit staticlib` requires a `.smith` or `.wasm` input file".to_string());
    }
    if emit_staticlib && matches!(target, Target::Wasm | Target::WasmComponent) {
        return Err(format!(
            "`--target {}` cannot be used with `--emit staticlib`: `--target` selects the native AOT target (defaults to host; supported: linux_x64, linux_arm64, macos_arm64, macos_x64)",
            target.name()
        ));
    }
    let can_emit_wit = target.is_component() || (emit_staticlib && !is_wasm);
    if emit_wit && !can_emit_wit {
        return Err("`--emit-wit` is only supported with `--target wasm_component`".to_string());
    }
    if check_wit.is_some() && !can_emit_wit {
        return Err("`--check-wit` is only supported with `--target wasm_component`".to_string());
    }
    Ok(Request {
        target,
        entry,
        output,
        root,
        task,
        timings,
        map,
        emit_staticlib,
        symbol_prefix,
        emit_abi_json,
        emit_wit,
        check_wit,
        watched: false,
        report,
        words,
    })
}

/// Checks the entry, `main.smith` unless a file is named, and reports its
/// errors, or else its warnings, writing no file. It fails if there are
/// any. With `--timings` it then prints how long each stage took.
fn check(args: &[OsString], timings: bool) -> Result<ExitCode, String> {
    check_reading(args, timings, &mut Vec::new())
}

/// `check`, which also says which files it read.
fn check_reading(
    args: &[OsString],
    timings: bool,
    read: &mut Vec<PathBuf>,
) -> Result<ExitCode, String> {
    let mut entry = None;
    for arg in args {
        let arg = text(arg)?;
        if arg == "--timings" || arg == "--watch" {
            return Err(flag_of_smith(arg, "check"));
        } else if arg.starts_with("--") {
            return Err(format!("unknown flag `{arg}`\n{USAGE}"));
        } else if entry.is_some() {
            return Err(format!("only one file can be checked\n{USAGE}"));
        } else {
            entry = Some(PathBuf::from(arg));
        }
    }
    if let Some(dir) = entry.as_deref()
        && dir.is_dir()
    {
        return check_directory(dir, timings, read);
    }
    let whole_project = entry.is_none();
    let (entry, project_root) = match entry {
        Some(path) => {
            let root = find_root_from(&path);
            (path, root)
        }
        None => match find_root() {
            Some(root) => {
                if let Some(members) = resolve_workspace(&root)? {
                    return check_workspace(&members, timings, read);
                }
                let entry =
                    if !Path::new("main.smith").is_file() && root.join("main.smith").is_file() {
                        root.join("main.smith")
                    } else {
                        PathBuf::from("main.smith")
                    };
                if !entry.is_file() {
                    return check_directory(&root, timings, read);
                }
                (entry, Some(root))
            }
            None => (PathBuf::from("main.smith"), None),
        },
    };
    let mut stages = Timings::new();
    let (source, files) = stages.stage("read", || {
        read.push(absolute(&entry));
        let (_, source) = read_entry(&entry)?;
        let files = match project_root {
            Some(root) => Files::in_folder(root, &entry)?,
            None => Files::in_current_folder(&entry)?,
        };
        Ok::<_, String>((source, files))
    })?;
    let project = files.project();
    let found = match smith::check_project_timed(&source, &project, &mut stages) {
        Ok(warnings) => warnings,
        Err(errors) => errors,
    };
    let mut report = files.render(&entry.to_string_lossy(), &source, &found);
    let mut failed = !found.is_empty();
    // A file that no `use` reached is read too, and what is wrong in it said,
    // though no build reads it.
    if whole_project {
        let unreached = stages.stage("read", || files.unreached());
        for name in unreached {
            if files.read.borrow().contains(&name) {
                continue;
            }
            let found = stages.stage("check", || smith::check_module(&name, &project));
            failed |= !found.is_empty();
            report.push_str(&files.render(&entry.to_string_lossy(), &source, &found));
        }
    }
    if timings {
        report.push_str(&stages.report());
        report.push('\n');
    }
    read.extend(files.paths());
    eprint!("{report}");
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Checks every member of a workspace in topological dependency order.
fn check_workspace(
    members: &[WorkspaceMember],
    timings: bool,
    read: &mut Vec<PathBuf>,
) -> Result<ExitCode, String> {
    let mut stages = Timings::new();
    let mut report = String::new();
    let mut failed = false;
    for member in members {
        let (member_report, member_failed) = check_package_dir(&member.dir, &mut stages, read)?;
        report.push_str(&member_report);
        failed |= member_failed;
    }
    if timings {
        report.push_str(&stages.report());
        report.push('\n');
    }
    eprint!("{report}");
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// Checks a single package directory (its `main.smith` if present, plus all
/// unreached `.smith` modules inside the package directory).
fn check_package_dir(
    dir: &Path,
    stages: &mut Timings,
    read: &mut Vec<PathBuf>,
) -> Result<(String, bool), String> {
    let mut report = String::new();
    let mut failed = false;
    let direct_main = dir.join("main.smith");
    if direct_main.is_file() {
        let (source, files) = stages.stage("read", || {
            read.push(absolute(&direct_main));
            let (_, source) = read_entry(&direct_main)?;
            let files = Files::in_folder(dir.to_path_buf(), &direct_main)?;
            Ok::<_, String>((source, files))
        })?;
        let project = files.project();
        let found = match smith::check_project_timed(&source, &project, stages) {
            Ok(warnings) => warnings,
            Err(errors) => errors,
        };
        report.push_str(&files.render(&direct_main.to_string_lossy(), &source, &found));
        failed |= !found.is_empty();
        let unreached = stages.stage("read", || files.unreached_in(dir));
        for name in unreached {
            if files.read.borrow().contains(&name) {
                continue;
            }
            let found = stages.stage("check", || smith::check_module(&name, &project));
            failed |= !found.is_empty();
            report.push_str(&files.render(&direct_main.to_string_lossy(), &source, &found));
        }
        read.extend(files.paths());
    } else {
        let (base, all_modules) = stages.stage("read", || {
            let base = Files::at(dir)?;
            let all_modules = base.unreached_in(dir);
            Ok::<_, String>((base, all_modules))
        })?;
        let project = base.project();
        for name in all_modules {
            if base.read.borrow().contains(&name) {
                continue;
            }
            let found = stages.stage("check", || smith::check_module(&name, &project));
            failed |= !found.is_empty();
            report.push_str(&base.render(&format!("{name}.smith"), b"", &found));
        }
        read.extend(base.paths());
    }
    Ok((report, failed))
}

/// Checks a directory: `main.smith` directly in `dir`, or every nested
/// `main.smith` and remaining `.smith` module under `dir`, resolving modules
/// from the nearest ancestor `project.smith` (or `dir` itself when none exists).
fn check_directory(dir: &Path, timings: bool, read: &mut Vec<PathBuf>) -> Result<ExitCode, String> {
    let dir_abs = normalize(&absolute(dir));
    if let Some(members) = resolve_workspace(&dir_abs)? {
        return check_workspace(&members, timings, read);
    }
    let root = find_root_from(&dir_abs).unwrap_or_else(|| dir_abs.clone());
    let mut stages = Timings::new();
    let mut report = String::new();
    let mut failed = false;
    let direct_main = dir.join("main.smith");
    if direct_main.is_file() {
        let (source, files) = stages.stage("read", || {
            read.push(absolute(&direct_main));
            let (_, source) = read_entry(&direct_main)?;
            let files = Files::in_folder(root, &direct_main)?;
            Ok::<_, String>((source, files))
        })?;
        let project = files.project();
        let found = match smith::check_project_timed(&source, &project, &mut stages) {
            Ok(warnings) => warnings,
            Err(errors) => errors,
        };
        report.push_str(&files.render(&direct_main.to_string_lossy(), &source, &found));
        failed |= !found.is_empty();
        let unreached = stages.stage("read", || files.unreached_in(&dir_abs));
        for name in unreached {
            if files.read.borrow().contains(&name) {
                continue;
            }
            let found = stages.stage("check", || smith::check_module(&name, &project));
            failed |= !found.is_empty();
            report.push_str(&files.render(&direct_main.to_string_lossy(), &source, &found));
        }
        read.extend(files.paths());
    } else {
        let (mains, all_modules) = stages.stage("read", || {
            let mut mains = Vec::new();
            main_files(&dir_abs, &mut mains);
            mains.sort();
            let base = Files::at(&root)?;
            let all_modules = base.unreached_in(&dir_abs);
            Ok::<_, String>((mains, all_modules))
        })?;
        if mains.is_empty() && all_modules.is_empty() {
            return Err(format!("{}: no `.smith` files found", dir.display()));
        }
        let mut checked = BTreeSet::new();
        for main_path in mains {
            let shown = main_path
                .strip_prefix(&root)
                .unwrap_or(&main_path)
                .to_string_lossy()
                .into_owned();
            let (source, files) = stages.stage("read", || {
                read.push(main_path.clone());
                let (_, source) = read_entry(&main_path)?;
                let files = Files::in_folder(root.clone(), &main_path)?;
                Ok::<_, String>((source, files))
            })?;
            let project = files.project();
            let found = match smith::check_project_timed(&source, &project, &mut stages) {
                Ok(warnings) => warnings,
                Err(errors) => errors,
            };
            report.push_str(&files.render(&shown, &source, &found));
            failed |= !found.is_empty();
            if let Some(entry_mod) = &files.entry {
                checked.insert(entry_mod.clone());
            }
            checked.extend(files.read.borrow().iter().cloned());
            read.extend(files.paths());
        }
        let base = Files::at(&root)?;
        let project = base.project();
        for name in all_modules {
            if checked.contains(&name) || base.read.borrow().contains(&name) {
                continue;
            }
            let found = stages.stage("check", || smith::check_module(&name, &project));
            failed |= !found.is_empty();
            report.push_str(&base.render(&format!("{name}.smith"), b"", &found));
        }
        read.extend(base.paths());
    }
    if timings {
        report.push_str(&stages.report());
        report.push('\n');
    }
    eprint!("{report}");
    Ok(if failed {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// All `main.smith` files below `folder`, skipping hidden folders.
fn main_files(folder: &Path, found: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            main_files(&path, found);
        } else if name == "main.smith" {
            found.push(path);
        }
    }
}

/// Reports each `hole(name)` in the entry, `main.smith` unless a file is
/// named, in the order they are written.
fn hole(args: &[OsString], timings: bool) -> Result<ExitCode, String> {
    let mut entry = None;
    for arg in args {
        let arg = text(arg)?;
        if arg == "--timings" || arg == "--watch" {
            return Err(flag_of_smith(arg, "hole"));
        } else if arg.starts_with("--") {
            return Err(format!("unknown flag `{arg}`\n{USAGE}"));
        } else if entry.is_some() {
            return Err(format!("only one file can be checked\n{USAGE}"));
        } else {
            entry = Some(PathBuf::from(arg));
        }
    }
    let (entry, project_root) = match entry {
        Some(path) => {
            let root = find_root_from(&path);
            (path, root)
        }
        None => match find_root() {
            Some(root) => {
                let entry =
                    if !Path::new("main.smith").is_file() && root.join("main.smith").is_file() {
                        root.join("main.smith")
                    } else {
                        PathBuf::from("main.smith")
                    };
                (entry, Some(root))
            }
            None => (PathBuf::from("main.smith"), None),
        },
    };
    let mut stages = Timings::new();
    let (source, files) = stages.stage("read", || {
        let (_, source) = read_entry(&entry)?;
        let files = match project_root {
            Some(root) => Files::in_folder(root, &entry)?,
            None => Files::in_current_folder(&entry)?,
        };
        Ok::<_, String>((source, files))
    })?;
    let project = files.project();
    match smith::holes_project_timed(&source, &project, &mut stages) {
        Ok(holes) => {
            let report = files.render(&entry.to_string_lossy(), &source, &holes);
            print!("{report}");
            if timings {
                eprintln!("{}", stages.report());
            }
            Ok(ExitCode::SUCCESS)
        }
        Err(errors) => {
            let mut report = files.render(&entry.to_string_lossy(), &source, &errors);
            if timings {
                report.push_str(&stages.report());
                report.push('\n');
            }
            eprint!("{report}");
            Ok(ExitCode::FAILURE)
        }
    }
}

/// `smith test`: runs the tests of every file of tests below the folder,
/// `x_test.smith`, of the file given, or of one or more folders given, and of
/// those the ones whose name holds the text after `--name`, as tasks of one
/// process. It says of each test whether it passed and what each failure says,
/// how many passed and failed, and the slowest, and fails when a test fails or
/// a file of tests is refused.
fn test(args: &[OsString], timings: bool) -> Result<ExitCode, String> {
    let cwd = std::env::current_dir().map_err(|e| format!("cannot find this folder: {e}"))?;
    let Chosen { target, name, seed } = tests_chosen(args, &cwd)?;
    let seed = seed.unwrap_or_else(fresh_seed);
    let runs: Vec<(PathBuf, Option<String>, Vec<String>)> = match target {
        TestTarget::Here => {
            let root = find_root_from(&cwd).unwrap_or(cwd);
            if let Some(members) = resolve_workspace(&root)? {
                let mut runs = Vec::new();
                for member in members {
                    let mut found = Vec::new();
                    test_files(&member.dir, &mut Vec::new(), &mut found);
                    found.sort();
                    if !found.is_empty() {
                        runs.push((member.dir, Some(member.rel), found));
                    }
                }
                runs
            } else {
                let mut found = Vec::new();
                test_files(&root, &mut Vec::new(), &mut found);
                found.sort();
                vec![(root, None, found)]
            }
        }
        TestTarget::File(root, file) => vec![(root, None, vec![file])],
        TestTarget::Dirs(dirs) => {
            let mut runs = Vec::with_capacity(dirs.len());
            for (shown, dir) in dirs {
                if let Some(members) = resolve_workspace(&dir)? {
                    let mut any = false;
                    for member in members {
                        let mut found = Vec::new();
                        test_files(&member.dir, &mut Vec::new(), &mut found);
                        found.sort();
                        if !found.is_empty() {
                            any = true;
                            runs.push((member.dir, Some(member.rel), found));
                        }
                    }
                    if !any {
                        return Err(format!("{shown}: no files of tests (`*_test.smith`) found"));
                    }
                    continue;
                }
                let root = find_root_from(&dir).unwrap_or_else(|| dir.clone());
                let mut above = relative_parts(&dir, &root);
                let mut found = Vec::new();
                test_files(&dir, &mut above, &mut found);
                found.sort();
                if found.is_empty() {
                    return Err(format!("{shown}: no files of tests (`*_test.smith`) found"));
                }
                runs.push((root, None, found));
            }
            runs
        }
    };
    let folder = std::env::temp_dir().join(format!("smith-test-{}", std::process::id()));
    let mut total = Ran {
        passed: 0,
        failed: 0,
        times: Vec::new(),
    };
    let result = (|| -> Result<(), String> {
        for (i, (dir, prefix, found)) in runs.iter().enumerate() {
            let sub = if runs.len() == 1 {
                folder.clone()
            } else {
                folder.join(i.to_string())
            };
            let ran = test_in(
                found,
                prefix.as_deref(),
                name.as_deref(),
                seed,
                dir,
                &sub,
                timings,
            )?;
            total.passed += ran.passed;
            total.failed += ran.failed;
            total.times.extend(ran.times);
        }
        Ok(())
    })();
    let _ = std::fs::remove_dir_all(&folder);
    result?;
    println!("{} passed, {} failed", total.passed, total.failed);
    let mut slowest = total.times;
    slowest.sort_by_key(|(ms, _)| std::cmp::Reverse(*ms));
    if !slowest.is_empty() {
        println!("slowest:");
        for (ms, test) in slowest.iter().take(SLOWEST) {
            println!("  {ms} ms {test}");
        }
    }
    Ok(if total.failed > 0 {
        ExitCode::FAILURE
    } else {
        ExitCode::SUCCESS
    })
}

/// How many of the slowest tests a run of `smith test` ends by listing.
const SLOWEST: usize = 5;

/// The seed of a run of `smith test` that is given none, which differs from
/// one run to the next, so that the properties are given other keys.
fn fresh_seed() -> u64 {
    let now = std::time::SystemTime::now()
        .duration_since(std::time::UNIX_EPOCH)
        .map_or(0, |d| d.as_nanos());
    (now as u64) ^ u64::from(std::process::id()).rotate_left(32)
}

/// What `smith test` is asked to run: every test below the project root (or
/// current folder), one file of tests (with its module root and path relative
/// to it), or one or more folders of tests (each with the argument as given
/// and its normalized absolute path).
enum TestTarget {
    Here,
    File(PathBuf, String),
    Dirs(Vec<(String, PathBuf)>),
}

/// What `smith test` is given, each when it is: the target of tests, the text
/// of `--name`, and the seed of `--seed`.
struct Chosen {
    target: TestTarget,
    name: Option<String>,
    seed: Option<u64>,
}

fn tests_chosen(args: &[OsString], cwd: &Path) -> Result<Chosen, String> {
    let (mut target, mut name, mut seed) = (TestTarget::Here, None, None);
    let mut args = args.iter();
    while let Some(arg) = args.next() {
        let arg = text(arg)?;
        match arg {
            "--timings" | "--watch" => return Err(flag_of_smith(arg, "test")),
            "--name" if name.is_some() => return Err("`--name` is given twice".to_string()),
            "--name" => {
                let Some(value) = args.next() else {
                    return Err(format!(
                        "`--name` is followed by the text a test's name holds\n{USAGE}"
                    ));
                };
                name = Some(text(value)?.to_string());
            }
            "--seed" if seed.is_some() => return Err("`--seed` is given twice".to_string()),
            "--seed" => {
                let value = args.next().map(|v| text(v)).transpose()?;
                let Some(n) = value.and_then(|v| v.parse().ok()) else {
                    return Err(format!(
                        "`--seed` is followed by the seed of a run, a whole number below 2^64\n{USAGE}"
                    ));
                };
                seed = Some(n);
            }
            _ if arg.starts_with('-') => {
                return Err(format!(
                    "unknown flag `{arg}`; the flags of `smith test` are --name and --seed\n{USAGE}"
                ));
            }
            _ => {
                let given = Path::new(arg);
                if given.is_dir() {
                    let dir = (arg.to_string(), normalize(&absolute(given)));
                    match &mut target {
                        TestTarget::Here => target = TestTarget::Dirs(vec![dir]),
                        TestTarget::Dirs(dirs) => dirs.push(dir),
                        TestTarget::File(_, _) => {
                            return Err(format!(
                                "`smith test` takes one file of tests or one or more folders\n{USAGE}"
                            ));
                        }
                    }
                } else {
                    match &target {
                        TestTarget::Here => {
                            let (root, file) = test_file(arg, cwd)?;
                            target = TestTarget::File(root, file);
                        }
                        TestTarget::File(_, _) => {
                            return Err(format!("`smith test` takes one file of tests\n{USAGE}"));
                        }
                        TestTarget::Dirs(_) => {
                            let _ = test_file(arg, cwd)?;
                            return Err(format!(
                                "`smith test` takes one file of tests or one or more folders\n{USAGE}"
                            ));
                        }
                    }
                }
            }
        }
    }
    Ok(Chosen { target, name, seed })
}

/// The module root and path from that root of a file of tests that `smith test`
/// is given.
fn test_file(arg: &str, cwd: &Path) -> Result<(PathBuf, String), String> {
    let given = Path::new(arg);
    let is_tests = given
        .file_name()
        .is_some_and(|n| smith::testing::is_test_file(&n.to_string_lossy()));
    if !is_tests {
        return Err(format!(
            "`{arg}` is not a file of tests, whose name ends in `_test.smith`"
        ));
    }
    if !given.is_file() {
        return Err(format!("{arg}: there is no such file"));
    }
    let whole = normalize(&absolute(given));
    let root = find_root_from(&whole).unwrap_or_else(|| normalize(cwd));
    let relative = whole.strip_prefix(&root).unwrap_or(&whole);
    let mut parts = Vec::new();
    for part in relative.components() {
        match part {
            Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
            Component::CurDir => {}
            _ => {
                return Err(format!(
                    "{arg}: a file of tests is in the folder `smith test` runs in, or below it"
                ));
            }
        }
    }
    Ok((root, parts.join("/")))
}

/// What a run of tests gave: how many passed and failed, where a file that is
/// refused counts as one that failed, and how long each test that ended took,
/// in milliseconds, with its file and name.
struct Ran {
    passed: usize,
    failed: usize,
    times: Vec<(u64, String)>,
}

/// A file of tests that a run builds: its path, the module it is, its text,
/// and its tests.
struct TestFile {
    path: String,
    module: String,
    source: String,
    tests: smith::testing::Tests,
    /// The tests chosen of it, each with its number in the run.
    chosen: Vec<(usize, String)>,
}

/// Builds one program of the tests chosen of the files, the executable in
/// `folder`, and runs it. A file whose tests are refused, or that the build
/// refuses, is said and left out, and the rest are built again without it.
fn test_in(
    found: &[String],
    prefix: Option<&str>,
    name: Option<&str>,
    seed: u64,
    root: &Path,
    folder: &Path,
    timings: bool,
) -> Result<Ran, String> {
    let mut ran = Ran {
        passed: 0,
        failed: 0,
        times: Vec::new(),
    };
    let mut stages = Timings::new();
    let mut files: Vec<TestFile> = Vec::new();
    let mut number = 0;
    stages.stage("read", || -> Result<(), String> {
        for path in found {
            let (_, bytes) = read_entry(&root.join(path))?;
            let source = String::from_utf8_lossy(&bytes).into_owned();
            let tests = match smith::testing::read(&source) {
                Ok(tests) => tests,
                Err(errors) => {
                    eprint!("{}", Files::at(root)?.render(path, &bytes, &errors));
                    ran.failed += 1;
                    continue;
                }
            };
            let chosen: Vec<(usize, String)> = (tests.tests.iter())
                .filter(|t| name.is_none_or(|n| t.name.contains(n)))
                .map(|t| {
                    number += 1;
                    (number - 1, t.name.clone())
                })
                .collect();
            if chosen.is_empty() {
                continue;
            }
            let module = path.trim_end_matches(".smith").replace('/', ".");
            files.push(TestFile {
                path: path.clone(),
                module,
                source,
                tests,
                chosen,
            });
        }
        Ok(())
    })?;
    if files.is_empty() {
        return Ok(ran);
    }
    let target = Target::host().ok_or_else(|| {
        format!(
            "this machine, {}, is not a target",
            Target::host_description()
        )
    })?;
    let width = std::thread::available_parallelism().map_or(1, std::num::NonZero::get);
    let built = loop {
        let (program, each) = stages.stage("read", || {
            let mut written = BTreeMap::new();
            let chosen: Vec<Vec<(usize, &str)>> = (files.iter())
                .map(|f| f.chosen.iter().map(|(k, n)| (*k, n.as_str())).collect())
                .collect();
            let shown: Vec<smith::testing::File> = (files.iter().zip(&chosen))
                .map(|(f, chosen)| {
                    written.insert(f.module.clone(), f.tests.module(&f.source, chosen));
                    smith::testing::File {
                        module: &f.module,
                        tests: &f.tests,
                        chosen,
                    }
                })
                .collect();
            let program = smith::testing::program(&shown, width, seed);
            let mut each = Files::at(root)?;
            each.written = written;
            Ok::<_, String>((program, each))
        })?;
        let built =
            smith::compile_tests_timed(program.as_bytes(), &each.project(), target, &mut stages);
        let errors = match built {
            Ok(built) => break built,
            Err(errors) => errors,
        };
        // A file of tests that an error is in is refused, and so is every
        // file when an error is in a module that is not a file of tests, or in
        // no module, which no file can then be said to be built without.
        let refused: Vec<usize> = (0..files.len())
            .filter(|&i| {
                errors
                    .iter()
                    .any(|e| e.module.as_deref() == Some(&files[i].path))
            })
            .collect();
        let elsewhere = errors.iter().any(|e| {
            e.module
                .as_ref()
                .is_some_and(|m| files.iter().all(|f| &f.path != m))
        });
        if refused.is_empty() || elsewhere {
            eprint!("{}", each.render("tests", program.as_bytes(), &errors));
            ran.failed += files.len();
            return Ok(ran);
        }
        for &i in &refused {
            let file = &files[i];
            // What is wrong in the functions written after the file is wrong
            // in the tests they call, which is said there.
            let lines = file.source.split('\n').count();
            let in_file: Vec<diag::Error> = (errors.iter())
                .filter(|e| e.module.as_deref() == Some(&file.path))
                .cloned()
                .collect();
            let theirs: Vec<diag::Error> = (in_file.iter())
                .filter(|e| e.pos.line <= lines)
                .cloned()
                .collect();
            let shown = if theirs.is_empty() { &in_file } else { &theirs };
            eprint!("{}", each.render("tests", program.as_bytes(), shown));
            ran.failed += 1;
        }
        for &i in refused.iter().rev() {
            files.remove(i);
        }
        if files.is_empty() {
            return Ok(ran);
        }
    };
    if timings {
        eprintln!("{}", stages.report());
    }
    let named: BTreeMap<usize, (String, bool)> = (files.iter())
        .flat_map(|f| {
            let shown_path = match prefix {
                Some(p) => format!("{p}/{}", f.path),
                None => f.path.clone(),
            };
            f.chosen.iter().map(move |(k, n)| {
                let property = f
                    .tests
                    .tests
                    .iter()
                    .any(|t| &t.name == n && t.is_property());
                (*k, (format!("{shown_path} {n}"), property))
            })
        })
        .collect();
    let mut unproved = BTreeMap::new();
    for (k, entry) in named {
        if built.proved.contains(&k) {
            println!("passed {} (proved)", entry.0);
            ran.passed += 1;
        } else {
            unproved.insert(k, entry);
        }
    }
    if !unproved.is_empty() {
        let executable = folder.join(target.executable_name("tests"));
        std::fs::create_dir_all(folder)
            .and_then(|()| write_executable(&executable, &built.executable, true))
            .map_err(|e| format!("{}: {e}", executable.display()))?;
        run_tests(&executable, root, &unproved, &mut ran)?;
    }
    Ok(ran)
}

/// Runs the program of the tests, and says what its records say of each
/// test, by its number: what else it prints is passed on as it is. A test
/// that no record is printed for, as the program ended first, failed. A test
/// took the time from the record that it began to the one that it is done.
fn run_tests(
    executable: &Path,
    cwd: &Path,
    named: &BTreeMap<usize, (String, bool)>,
    ran: &mut Ran,
) -> Result<(), String> {
    use std::io::{BufRead, Read, Write};
    let failed = |e: std::io::Error| format!("{}: {e}", executable.display());
    let mut child = run(
        executable,
        &[],
        Some(cwd),
        None,
        None,
        None,
        std::process::Stdio::piped(),
    )
    .map_err(failed)?;
    let mut said = std::io::BufReader::new(child.stdout.take().expect("piped"));
    let mut seen = BTreeSet::new();
    let mut began = BTreeMap::new();
    let mut line = Vec::new();
    loop {
        line.clear();
        if said.read_until(b'\n', &mut line).map_err(failed)? == 0 {
            break;
        }
        let text = String::from_utf8_lossy(&line);
        let Some(record) = text
            .trim_end_matches('\n')
            .strip_prefix(smith::testing::RECORD)
        else {
            let mut out = std::io::stdout();
            let _ = out.write_all(&line).and_then(|()| out.flush());
            continue;
        };
        let words: Vec<&str> = record.split(' ').collect();
        let Some((k, (test, property))) = (words.get(1))
            .and_then(|k| k.parse().ok())
            .and_then(|k: usize| named.get_key_value(&k))
        else {
            continue;
        };
        match words[0] {
            "began" => {
                began.insert(*k, std::time::Instant::now());
                continue;
            }
            "done" => {
                if let Some(at) = began.get(k) {
                    let ms = u64::try_from(at.elapsed().as_millis()).unwrap_or(u64::MAX);
                    ran.times.push((ms, test.clone()));
                }
                continue;
            }
            "passed" if *property => {
                println!("passed {test} ({} runs)", smith::testing::RUNS);
                ran.passed += 1;
            }
            "passed" => {
                println!("passed {test}");
                ran.passed += 1;
            }
            "failed" => {
                let size: usize = words.get(2).and_then(|n| n.parse().ok()).unwrap_or(0);
                let mut message = vec![0; size + 1];
                said.read_exact(&mut message).map_err(failed)?;
                message.pop();
                println!("failed {test}");
                eprintln!("{}", String::from_utf8_lossy(&message));
                ran.failed += 1;
            }
            _ => {
                let why = match words.get(2) {
                    Some(&"out_of_memory") => "it ran out of memory",
                    _ => "a write of it was refused",
                };
                println!("failed {test}");
                eprintln!("{test}: the test ended before it gave a result, as {why}");
                ran.failed += 1;
            }
        }
        seen.insert(*k);
    }
    child.wait().map_err(failed)?;
    for (k, (test, _)) in named {
        if !seen.contains(k) {
            println!("failed {test}");
            eprintln!("{test}: the test did not end, as the run of the tests ended first");
            ran.failed += 1;
        }
    }
    Ok(())
}

/// The files of tests below the folder, by their paths from the root, but
/// those in hidden folders.
fn test_files(folder: &Path, above: &mut Vec<String>, found: &mut Vec<String>) {
    let Ok(entries) = std::fs::read_dir(folder) else {
        return;
    };
    for entry in entries.flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with('.') {
            continue;
        }
        if path.is_dir() {
            above.push(name);
            test_files(&path, above, found);
            above.pop();
        } else if smith::testing::is_test_file(&name) {
            let mut parts = above.clone();
            parts.push(name);
            found.push(parts.join("/"));
        }
    }
}

/// A resolved member of a workspace in `project.smith`.
struct WorkspaceMember {
    /// Relative path as written in `Workspace(members: [...])`.
    rel: String,
    /// Normalized absolute directory of the member.
    dir: PathBuf,
    /// Parsed manifest of the member's `project.smith`.
    manifest: project::Manifest,
}

/// Reads and parses `<root>/project.smith` when present.
fn read_manifest(root: &Path) -> Result<Option<project::Manifest>, String> {
    let file = root.join("project.smith");
    if !file.is_file() {
        return Ok(None);
    }
    let source = std::fs::read_to_string(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    project::manifest(&source)
        .map(Some)
        .map_err(|e| format!("{}: {e}", file.display()))
}

fn is_valid_module_prefix(prefix: &str) -> bool {
    !prefix.is_empty()
        && prefix != "std"
        && prefix
            .bytes()
            .all(|b| b.is_ascii_alphanumeric() || b == b'_')
}

/// Resolves all direct and transitive `Local` dependencies of the package at
/// `root`, returning `(package_name, prefix -> normalized_dir)`.
fn resolve_locals(root: &Path) -> Result<(Option<String>, BTreeMap<String, PathBuf>), String> {
    let abs_root = normalize(&absolute(root));
    let Some(root_manifest) = read_manifest(&abs_root)? else {
        return Ok((None, BTreeMap::new()));
    };
    let root_name = root_manifest.package.clone().unwrap_or_else(|| {
        abs_root
            .file_name()
            .map_or_else(|| "root".to_string(), |n| n.to_string_lossy().into_owned())
    });
    let mut locals: BTreeMap<String, PathBuf> = BTreeMap::new();
    let mut visited: BTreeSet<PathBuf> = BTreeSet::new();
    let mut stack: Vec<(PathBuf, String)> = vec![(abs_root.clone(), root_name)];
    resolve_locals_dfs(
        &abs_root,
        &root_manifest.local,
        &mut stack,
        &mut visited,
        &mut locals,
    )?;
    Ok((root_manifest.package, locals))
}

fn resolve_locals_dfs(
    pkg_dir: &Path,
    deps: &[project::LocalDep],
    stack: &mut Vec<(PathBuf, String)>,
    visited: &mut BTreeSet<PathBuf>,
    locals: &mut BTreeMap<String, PathBuf>,
) -> Result<(), String> {
    let declaring_manifest = pkg_dir.join("project.smith");
    for dep in deps {
        let dep_dir = normalize(&pkg_dir.join(&dep.path));
        if !dep_dir.is_dir() {
            return Err(format!(
                "{}: local dependency `{}` not found at {}",
                declaring_manifest.display(),
                dep.path,
                dep_dir.display()
            ));
        }
        let dep_manifest_path = dep_dir.join("project.smith");
        if !dep_manifest_path.is_file() {
            return Err(format!(
                "{}: local dependency `{}` has no project.smith at {}",
                declaring_manifest.display(),
                dep.path,
                dep_dir.display()
            ));
        }
        let dep_manifest = read_manifest(&dep_dir)?.ok_or_else(|| {
            format!(
                "{}: local dependency `{}` has no project.smith",
                declaring_manifest.display(),
                dep.path
            )
        })?;
        let Some(dep_pkg_name) = dep_manifest.package.as_deref().filter(|n| !n.is_empty()) else {
            return Err(format!(
                "{}: local dependency `{}` does not declare `package = Package(name: \"...\")`",
                dep_manifest_path.display(),
                dep.path
            ));
        };
        if let Some(pos) = stack.iter().position(|(p, _)| p == &dep_dir) {
            let mut cycle: Vec<&str> = stack[pos..].iter().map(|(_, n)| n.as_str()).collect();
            cycle.push(dep_pkg_name);
            return Err(format!("local dependency cycle: {}", cycle.join(" -> ")));
        }
        let prefix = dep.alias.as_deref().unwrap_or(dep_pkg_name).to_string();
        if !is_valid_module_prefix(&prefix) {
            return Err(format!(
                "{}: invalid local dependency module prefix `{prefix}` for `{}`",
                declaring_manifest.display(),
                dep.path
            ));
        }
        if let Some(existing) = locals.get(&prefix) {
            if existing != &dep_dir {
                return Err(format!(
                    "duplicate local dependency prefix `{prefix}`: both {} and {} use `{prefix}`; set `alias:` on one of them",
                    existing.display(),
                    dep_dir.display()
                ));
            }
        } else {
            locals.insert(prefix, dep_dir.clone());
        }
        if visited.contains(&dep_dir) {
            continue;
        }
        stack.push((dep_dir.clone(), dep_pkg_name.to_string()));
        resolve_locals_dfs(&dep_dir, &dep_manifest.local, stack, visited, locals)?;
        stack.pop();
        visited.insert(dep_dir);
    }
    Ok(())
}

/// Resolves a workspace at `ws_root` into its members in topological
/// dependency order (dependencies before dependents), or `Ok(None)` if
/// `ws_root/project.smith` does not declare `workspace = Workspace(...)`.
fn resolve_workspace(ws_root: &Path) -> Result<Option<Vec<WorkspaceMember>>, String> {
    let abs_root = normalize(&absolute(ws_root));
    let Some(manifest) = read_manifest(&abs_root)? else {
        return Ok(None);
    };
    let Some(raw_members) = manifest.workspace_members else {
        return Ok(None);
    };
    let ws_file = abs_root.join("project.smith");
    if raw_members.is_empty() {
        return Err(format!("{}: workspace has no members", ws_file.display()));
    }
    let mut members: Vec<WorkspaceMember> = Vec::with_capacity(raw_members.len());
    let mut member_locals: Vec<Vec<PathBuf>> = Vec::with_capacity(raw_members.len());
    let mut dir_to_idx: BTreeMap<PathBuf, usize> = BTreeMap::new();
    for rel in raw_members {
        let member_dir = normalize(&abs_root.join(&rel));
        if !member_dir.is_dir() {
            return Err(format!(
                "{}: workspace member `{rel}` not found at {}",
                ws_file.display(),
                member_dir.display()
            ));
        }
        if !member_dir.join("project.smith").is_file() {
            return Err(format!(
                "{}: workspace member `{rel}` has no project.smith",
                ws_file.display()
            ));
        }
        if dir_to_idx.contains_key(&member_dir) {
            return Err(format!(
                "{}: duplicate workspace member `{rel}`",
                ws_file.display()
            ));
        }
        let member_manifest = read_manifest(&member_dir)?.unwrap_or_default();
        let (_, locals) = resolve_locals(&member_dir)?;
        let dep_dirs: Vec<PathBuf> = locals.into_values().collect();
        dir_to_idx.insert(member_dir.clone(), members.len());
        members.push(WorkspaceMember {
            rel,
            dir: member_dir,
            manifest: member_manifest,
        });
        member_locals.push(dep_dirs);
    }

    // Post-order DFS topological sort (dependencies before dependents),
    // preserving declared order for independent members.
    let mut state = vec![0u8; members.len()];
    let mut order = Vec::with_capacity(members.len());
    fn visit(
        i: usize,
        members: &[WorkspaceMember],
        member_locals: &[Vec<PathBuf>],
        dir_to_idx: &BTreeMap<PathBuf, usize>,
        state: &mut [u8],
        order: &mut Vec<usize>,
    ) -> Result<(), String> {
        if state[i] == 2 {
            return Ok(());
        }
        if state[i] == 1 {
            return Err(format!(
                "workspace dependency cycle involving `{}`",
                members[i].rel
            ));
        }
        state[i] = 1;
        for dep_dir in &member_locals[i] {
            if let Some(&j) = dir_to_idx.get(dep_dir) {
                visit(j, members, member_locals, dir_to_idx, state, order)?;
            }
        }
        state[i] = 2;
        order.push(i);
        Ok(())
    }
    for i in 0..members.len() {
        visit(
            i,
            &members,
            &member_locals,
            &dir_to_idx,
            &mut state,
            &mut order,
        )?;
    }
    let mut slots: Vec<Option<WorkspaceMember>> = members.into_iter().map(Some).collect();
    let ordered = order
        .into_iter()
        .map(|i| slots[i].take().expect("each member visited once"))
        .collect();
    Ok(Some(ordered))
}

/// If `smith build` is run at a workspace root with no explicit file, task, or
/// `--report`, builds every workspace member in topological dependency order.
fn try_build_workspace(args: &[OsString], timings: bool) -> Result<Option<ExitCode>, String> {
    let mut target_arg: Option<String> = None;
    let mut map = false;
    let mut emit_wit = false;
    let mut check_wit: Option<PathBuf> = None;
    let mut iter = args.iter();
    while let Some(arg) = iter.next() {
        let arg = text(arg)?;
        if arg == "--target" {
            let Some(name) = iter.next() else {
                return Ok(None);
            };
            target_arg = Some(text(name)?.to_string());
        } else if arg == "--report" || arg == "-o" {
            return Ok(None);
        } else if arg == "--emit-wit" {
            emit_wit = true;
        } else if arg == "--check-wit" {
            let Some(path) = iter.next() else {
                return Ok(None);
            };
            check_wit = Some(PathBuf::from(text(path)?));
        } else if arg == "--map" {
            map = true;
        } else if arg == "--timings" || arg == "--watch" || arg.starts_with("--") {
            return Ok(None);
        } else {
            // An explicit file or task was given; let normal `smith build` handle it.
            return Ok(None);
        }
    }
    let Some(root) = find_root() else {
        return Ok(None);
    };
    let Some(members) = resolve_workspace(&root)? else {
        return Ok(None);
    };
    let explicit_target = match target_arg.as_deref() {
        Some(name) => Some(parse_target(name)?),
        None => None,
    };
    let host_target = || {
        Target::host().ok_or_else(|| {
            format!(
                "this machine, {}, is not a target; choose one with --target",
                Target::host_description()
            )
        })
    };
    let mut stages = Timings::new();
    for member in &members {
        let main_path = member.dir.join("main.smith");
        if main_path.is_file() {
            let target = match explicit_target {
                Some(t) => t,
                None => match member.manifest.target {
                    Some(t) => t,
                    None => host_target()?,
                },
            };
            if emit_wit && !target.is_component() {
                return Err(
                    "`--emit-wit` is only supported with `--target wasm_component`".to_string(),
                );
            }
            if check_wit.is_some() && !target.is_component() {
                return Err(
                    "`--check-wit` is only supported with `--target wasm_component`".to_string(),
                );
            }
            let req = Request {
                target,
                entry: main_path,
                output: None,
                root: Some(member.dir.clone()),
                task: None,
                timings,
                map,
                emit_staticlib: false,
                symbol_prefix: None,
                emit_abi_json: false,
                emit_wit,
                check_wit: check_wit.clone(),
                watched: false,
                report: None,
                words: Vec::new(),
            };
            build_with_beside(&req, &mut Vec::new())?;
        } else {
            let (report, failed) = check_package_dir(&member.dir, &mut stages, &mut Vec::new())?;
            if failed {
                return Err(report.strip_suffix('\n').unwrap_or(&report).to_string());
            }
        }
    }
    Ok(Some(ExitCode::SUCCESS))
}

/// The files of the project a command runs in, which is the folder it runs in:
/// the module `db.transaction` is the file `db/transaction.smith` below it.
struct Files {
    root: PathBuf,
    /// The package's own declared `Package(name: ...)` when present.
    package_name: Option<String>,
    /// Resolved `Local` dependencies: module prefix -> normalized package root.
    locals: BTreeMap<String, PathBuf>,
    /// The module the entry is, when its path below the root gives it one.
    entry: Option<String>,
    /// The modules a `use` has read, in the order they were asked for.
    read: RefCell<BTreeSet<String>>,
    /// The modules whose text is written here and not read from their file:
    /// `project` when a task is built, which is `project.smith` without the
    /// lines the compiler reads no further, and a file of tests with the
    /// functions after it that call its tests.
    written: BTreeMap<String, String>,
}

impl Files {
    fn in_current_folder(entry: &Path) -> Result<Files, String> {
        let root = std::env::current_dir().map_err(|e| format!("cannot find this folder: {e}"))?;
        Self::in_folder(root, entry)
    }

    fn in_folder(root: PathBuf, entry: &Path) -> Result<Files, String> {
        let abs_root = normalize(&absolute(&root));
        let (package_name, locals) = resolve_locals(&abs_root)?;
        let abs_entry = normalize(&absolute(entry));
        let relative = abs_entry.strip_prefix(&abs_root).unwrap_or(entry);
        let mut parts: Vec<String> = Vec::new();
        for part in relative.with_extension("").components() {
            match part {
                Component::Normal(name) => parts.push(name.to_string_lossy().into_owned()),
                Component::CurDir => {}
                _ => {
                    parts.clear();
                    break;
                }
            }
        }
        let entry = (!parts.is_empty()).then(|| parts.join("."));
        Ok(Files {
            root: abs_root,
            package_name,
            locals,
            entry,
            read: RefCell::new(BTreeSet::new()),
            written: BTreeMap::new(),
        })
    }

    /// The files of the project in the folder, built from no file of it.
    fn at(root: &Path) -> Result<Files, String> {
        let abs_root = normalize(&absolute(root));
        let (package_name, locals) = resolve_locals(&abs_root)?;
        Ok(Files {
            root: abs_root,
            package_name,
            locals,
            entry: None,
            read: RefCell::new(BTreeSet::new()),
            written: BTreeMap::new(),
        })
    }

    /// Resolves a dotted module name (e.g., `a2ui.card` or `db.transaction`)
    /// to its file path, checking mounted `Local` dependencies first.
    fn resolve_module_path(&self, module: &str) -> PathBuf {
        if let Some((prefix, rest)) = module.split_once('.') {
            if let Some(dep_root) = self.locals.get(prefix) {
                return dep_root.join(format!("{}.smith", rest.replace('.', "/")));
            }
            if self.package_name.as_deref() == Some(prefix) {
                let direct = self
                    .root
                    .join(format!("{}.smith", module.replace('.', "/")));
                if direct.is_file() {
                    return direct;
                }
                return self.root.join(format!("{}.smith", rest.replace('.', "/")));
            }
        }
        self.root
            .join(format!("{}.smith", module.replace('.', "/")))
    }

    /// The files of the modules that have been read.
    fn paths(&self) -> Vec<PathBuf> {
        let read = self.read.borrow();
        read.iter()
            .map(|module| self.resolve_module_path(module))
            .collect()
    }

    fn project(&self) -> smith::Project<'_> {
        smith::Project {
            files: self,
            entry: self.entry.as_deref(),
        }
    }
}

impl smith::Source for Files {
    /// The text of the file of the module with the name, which is noted as
    /// read.
    fn source(&self, module: &str) -> Option<String> {
        if let Some(text) = self.written.get(module) {
            self.read.borrow_mut().insert(module.to_string());
            return Some(text.clone());
        }
        let path = self.resolve_module_path(module);
        let bytes = std::fs::read(path).ok()?;
        self.read.borrow_mut().insert(module.to_string());
        Some(String::from_utf8_lossy(&bytes).into_owned())
    }
}

impl Files {
    /// Writes errors, showing the line of a module from its file.
    fn render(&self, file: &str, source: &[u8], errors: &[diag::Error]) -> String {
        diag::render_with(file, source, errors, &|module| match module {
            path if path.ends_with(".smith") => {
                let mod_name = path.trim_end_matches(".smith").replace('/', ".");
                let resolved = self.resolve_module_path(&mod_name);
                std::fs::read(&resolved)
                    .or_else(|_| std::fs::read(self.root.join(path)))
                    .map_or_else(
                        |_| String::new(),
                        |bytes| String::from_utf8_lossy(&bytes).into_owned(),
                    )
            }
            std => smith::library_text(std).to_string(),
        })
    }

    /// The modules of the project's files that no `use` has read, which are
    /// all the files below the root but the entry and the hidden folders.
    fn unreached(&self) -> Vec<String> {
        self.unreached_in(&self.root)
    }

    /// The modules of the project's files below `folder` that no `use` has
    /// read, excluding the entry and hidden folders.
    fn unreached_in(&self, folder: &Path) -> Vec<String> {
        let mut found = BTreeSet::new();
        let mut above = relative_parts(&normalize(&absolute(folder)), &self.root);
        self.collect(folder, &mut above, &mut found);
        let read = self.read.borrow();
        found
            .into_iter()
            .filter(|m| !read.contains(m) && Some(m) != self.entry.as_ref())
            .collect()
    }

    fn collect(&self, folder: &Path, above: &mut Vec<String>, found: &mut BTreeSet<String>) {
        let Ok(entries) = std::fs::read_dir(folder) else {
            return;
        };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if name.starts_with('.') {
                continue;
            }
            if path.is_dir() {
                above.push(name);
                self.collect(&path, above, found);
                above.pop();
            } else if let Some(stem) = name.strip_suffix(".smith")
                && !stem.is_empty()
                && !stem.contains('.')
            {
                let mut module = above.clone();
                module.push(stem.to_string());
                found.insert(module.join("."));
            }
        }
    }
}

/// The stem of an entry's name, and its text.
fn read_entry(entry: &Path) -> Result<(&std::ffi::OsStr, Vec<u8>), String> {
    let shown = entry.display();
    let stem = match (entry.extension(), entry.file_stem()) {
        (Some(ext), Some(stem)) if ext == "smith" && !stem.is_empty() => stem,
        _ => return Err(format!("{shown}: a Smith file's name ends in .smith")),
    };
    let source = std::fs::read(entry).map_err(|e| format!("{shown}: {e}"))?;
    Ok((stem, source))
}

fn build_with_runtime(request: &Request) -> Result<(PathBuf, bool, bool), String> {
    let mut timings = Timings::new();
    let result = build_timed(request, &mut timings, &mut Vec::new())
        .map(|(path, _, uses_gpu, uses_window)| (path, uses_gpu, uses_window));
    match (result, request.timings) {
        (Ok(built), true) => {
            eprintln!("{}", timings.report());
            Ok(built)
        }
        (Err(message), true) => Err(format!("{message}\n{}", timings.report())),
        (result, false) => result,
    }
}

/// `build`, which also says which files it read.
fn build_reading(request: &Request, read: &mut Vec<PathBuf>) -> Result<PathBuf, String> {
    build_with_beside(request, read).map(|(path, _)| path)
}

/// `build`, returning the executable path and any beside files written with it.
fn build_with_beside(
    request: &Request,
    read: &mut Vec<PathBuf>,
) -> Result<(PathBuf, Vec<PathBuf>), String> {
    let mut timings = Timings::new();
    let result =
        build_timed(request, &mut timings, read).map(|(path, beside, _, _)| (path, beside));
    match (result, request.timings) {
        (Ok(built), true) => {
            eprintln!("{}", timings.report());
            Ok(built)
        }
        (Err(message), true) => Err(format!("{message}\n{}", timings.report())),
        (result, false) => result,
    }
}

/// Builds the entry into an executable in the current folder, and returns
/// its path, any files written beside it, whether it dispatches GPU compute
/// operations, and whether it uses the native windowing runtime.
fn build_timed(
    request: &Request,
    timings: &mut Timings,
    read: &mut Vec<PathBuf>,
) -> Result<(PathBuf, Vec<PathBuf>, bool, bool), String> {
    if let Some(task) = &request.task {
        return build_task(task, request, timings, read)
            .map(|(path, uses_gpu, uses_window)| (path, Vec::new(), uses_gpu, uses_window));
    }
    if request.emit_staticlib {
        return build_staticlib(request, timings, read);
    }
    if request.entry.extension().is_some_and(|e| e == "wasm") {
        return build_wasm_aot(request, timings, read);
    }
    let entry = &request.entry;
    let (stem, source, files) = timings.stage("read", || {
        read.push(absolute(entry));
        let (stem, source) = read_entry(entry)?;
        let files = match &request.root {
            Some(root) => Files::in_folder(root.clone(), entry)?,
            None => Files::in_current_folder(entry)?,
        };
        Ok::<_, String>((stem, source, files))
    })?;
    let compiled = smith::compile_project_files_timed(
        &source,
        &files.project(),
        request.target,
        request.map,
        request.watched,
        timings,
    );
    read.extend(files.paths());
    let built = compiled.map_err(|errors| {
        let file = entry.to_string_lossy();
        let text = files.render(&file, &source, &errors);
        text.strip_suffix('\n').unwrap_or(&text).to_string()
    })?;
    let uses_gpu = built.uses_gpu;
    let uses_window = built.uses_window;
    if let Some(wit_path) = &request.check_wit {
        read.push(absolute(wit_path));
        let contract = std::fs::read_to_string(wit_path)
            .map_err(|e| format!("{}: {e}", wit_path.display()))?;
        let generated = built
            .beside
            .iter()
            .find(|(ext, _)| *ext == "wit")
            .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
            .ok_or_else(|| "component build produced no WIT interface to check".to_string())?;
        if let Err(mismatches) = smith::target::check_wit(generated, &contract) {
            return Err(format!("{}: {}", wit_path.display(), mismatches.join("\n")));
        }
    }
    let _ = request.emit_wit;
    let cwd = files.root.clone();
    let name = if stem == "main" {
        cwd.file_name().unwrap_or(stem)
    } else {
        stem
    };
    let output = match &request.output {
        Some(path) => path.clone(),
        None => cwd.join(request.target.executable_name(&name.to_string_lossy())),
    };
    let mut beside_paths = Vec::new();
    timings
        .stage("write", || {
            write_executable(&output, &built.executable, request.target.is_machine_code())?;
            for (extension, bytes) in &built.beside {
                let beside = output.with_extension(extension);
                write_executable(&beside, bytes, false)?;
                beside_paths.push(beside);
            }
            if let Some(map) = built.map_text() {
                write_executable(&output.with_extension("map"), map.as_bytes(), false)?;
            }
            Ok(())
        })
        .map_err(|e: std::io::Error| format!("{}: {e}", output.display()))?;
    Ok((output, beside_paths, uses_gpu, uses_window))
}

/// AOT-compiles a core WebAssembly module (`\0asm\x01\0\0\0`) or Component Model
/// binary (`\0asm\x0d\0\x01\0`) directly into a native executable via
/// `decode -> lower -> scalar::passes -> Target::emit`.
fn build_wasm_aot(
    request: &Request,
    timings: &mut Timings,
    read: &mut Vec<PathBuf>,
) -> Result<(PathBuf, Vec<PathBuf>, bool, bool), String> {
    let entry = &request.entry;
    if !request.target.is_machine_code() || request.target.is_freestanding() {
        return Err(format!(
            "cannot AOT-compile {} to target `{}`; choose a native target",
            entry.display(),
            request.target.name()
        ));
    }
    let stem = entry
        .file_stem()
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{}: missing file stem", entry.display()))?;
    let bytes = timings.stage("read", || {
        read.push(absolute(entry));
        std::fs::read(entry).map_err(|e| format!("{}: {e}", entry.display()))
    })?;
    let program = if smith::wasm_component_aot::is_component_binary(&bytes) {
        let component = timings.stage("decode", || {
            smith::wasm_component_aot::decode_component(&bytes)
                .map_err(|e| format!("{}: {e}", entry.display()))
        })?;
        timings.stage("lower", || {
            smith::wasm_component_aot::lower_component(&component)
                .map(|c| c.into_program())
                .map_err(|e| format!("{}: {e}", entry.display()))
        })?
    } else {
        let module = timings.stage("decode", || {
            let m = smith::wasm_decode::decode_module(&bytes)
                .map_err(|e| format!("{}: {e}", entry.display()))?;
            smith::wasm_decode::validate_module(&m)
                .map_err(|e| format!("{}: {e}", entry.display()))?;
            Ok::<_, String>(m)
        })?;
        timings.stage("lower", || {
            smith::wasm_lower::lower_to_program(&module)
                .map_err(|e| format!("{}: {e}", entry.display()))
        })?
    };
    let optimized = timings.stage("passes", || smith::scalar::passes(&program));
    let executable = timings.stage("emit", || request.target.emit(&optimized));
    let output = match &request.output {
        Some(path) => path.clone(),
        None => {
            let cwd =
                std::env::current_dir().map_err(|e| format!("cannot find this folder: {e}"))?;
            cwd.join(request.target.executable_name(&stem.to_string_lossy()))
        }
    };
    timings
        .stage("write", || write_executable(&output, &executable, true))
        .map_err(|e: std::io::Error| format!("{}: {e}", output.display()))?;
    Ok((output, Vec::new(), false, false))
}

/// AOT-compiles a `.smith` program/component or a `.wasm` core module / Component
/// Model binary into an embeddable C-ABI static library (`lib<name>.a`) and
/// companion C header (`<name>.h`).
fn build_staticlib(
    request: &Request,
    timings: &mut Timings,
    read: &mut Vec<PathBuf>,
) -> Result<(PathBuf, Vec<PathBuf>, bool, bool), String> {
    let entry = &request.entry;
    if !request.target.supports_staticlib() {
        return Err(format!(
            "target `{}` does not support `--emit staticlib` (supported: linux_x64, linux_arm64, macos_arm64, macos_x64)",
            request.target.name()
        ));
    }
    let stem = entry
        .file_stem()
        .and_then(|s| s.to_str())
        .filter(|s| !s.is_empty())
        .ok_or_else(|| format!("{}: missing file stem", entry.display()))?;

    let (archive_path, header_path, lib_name) = match &request.output {
        None => {
            let cwd =
                std::env::current_dir().map_err(|e| format!("cannot find this folder: {e}"))?;
            (
                cwd.join(format!("lib{stem}.a")),
                cwd.join(format!("{stem}.h")),
                stem.to_string(),
            )
        }
        Some(out) => {
            let out_str = out.to_string_lossy();
            if out.is_dir()
                || out_str.ends_with(std::path::MAIN_SEPARATOR)
                || out_str.ends_with('/')
            {
                (
                    out.join(format!("lib{stem}.a")),
                    out.join(format!("{stem}.h")),
                    stem.to_string(),
                )
            } else if out.extension().is_some_and(|e| e == "a") {
                let raw_stem = out
                    .file_stem()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(stem);
                let name = raw_stem.strip_prefix("lib").unwrap_or(raw_stem).to_string();
                let header = out.with_file_name(format!("{name}.h"));
                (out.clone(), header, name)
            } else {
                let name = out
                    .file_name()
                    .and_then(|s| s.to_str())
                    .filter(|s| !s.is_empty())
                    .unwrap_or(stem)
                    .to_string();
                let archive = out.with_file_name(format!("lib{name}.a"));
                let header = out.with_file_name(format!("{name}.h"));
                (archive, header, name)
            }
        }
    };

    let symbol_prefix = request.symbol_prefix.clone().unwrap_or(lib_name);
    let mut wit_output: Option<Vec<u8>> = None;
    let bytes = if entry.extension().is_some_and(|e| e == "wasm") {
        timings.stage("read", || {
            read.push(absolute(entry));
            std::fs::read(entry).map_err(|e| format!("{}: {e}", entry.display()))
        })?
    } else {
        let (_stem, source, files) = timings.stage("read", || {
            read.push(absolute(entry));
            let (stem, source) = read_entry(entry)?;
            let files = match &request.root {
                Some(root) => Files::in_folder(root.clone(), entry)?,
                None => Files::in_current_folder(entry)?,
            };
            Ok::<_, String>((stem, source, files))
        })?;
        let project_target = package_target(request.root.as_deref())?;
        let wasm_target = if request.emit_wit
            || request.check_wit.is_some()
            || project_target == Some(Target::WasmComponent)
        {
            Target::WasmComponent
        } else if project_target == Some(Target::Wasm) {
            Target::Wasm
        } else if smith::prefers_component(&source) {
            Target::WasmComponent
        } else {
            Target::Wasm
        };
        let compiled = smith::compile_project_files_timed(
            &source,
            &files.project(),
            wasm_target,
            false,
            request.watched,
            timings,
        );
        read.extend(files.paths());
        let built = compiled.map_err(|errors| {
            let file = entry.to_string_lossy();
            let text = files.render(&file, &source, &errors);
            text.strip_suffix('\n').unwrap_or(&text).to_string()
        })?;
        if let Some(wit_path) = &request.check_wit {
            read.push(absolute(wit_path));
            let contract = std::fs::read_to_string(wit_path)
                .map_err(|e| format!("{}: {e}", wit_path.display()))?;
            let generated = built
                .beside
                .iter()
                .find(|(ext, _)| *ext == "wit")
                .and_then(|(_, bytes)| std::str::from_utf8(bytes).ok())
                .ok_or_else(|| "component build produced no WIT interface to check".to_string())?;
            if let Err(mismatches) = smith::target::check_wit(generated, &contract) {
                return Err(format!("{}: {}", wit_path.display(), mismatches.join("\n")));
            }
        }
        if request.emit_wit
            && let Some((_, wit_bytes)) = built.beside.iter().find(|(ext, _)| *ext == "wit")
        {
            wit_output = Some(wit_bytes.clone());
        }
        built.executable
    };

    let embed = if smith::wasm_component_aot::is_component_binary(&bytes) {
        let comp = timings.stage("decode", || {
            smith::wasm_component_aot::decode_component(&bytes)
                .map_err(|e| format!("{}: {e}", entry.display()))
        })?;
        timings.stage("lower", || {
            smith::wasm_component_aot::lower_component_embeddable(
                &comp,
                &smith::wasm_lower::EmbedOptions {
                    prefix: symbol_prefix.clone(),
                },
            )
            .map_err(|e| format!("{}: {e}", entry.display()))
        })?
    } else {
        let module = timings.stage("decode", || {
            let m = smith::wasm_decode::decode_module(&bytes)
                .map_err(|e| format!("{}: {e}", entry.display()))?;
            smith::wasm_decode::validate_module(&m)
                .map_err(|e| format!("{}: {e}", entry.display()))?;
            Ok::<_, String>(m)
        })?;
        timings.stage("lower", || {
            smith::wasm_lower::lower_embeddable(
                &module,
                &smith::wasm_lower::EmbedOptions {
                    prefix: symbol_prefix.clone(),
                },
            )
            .map_err(|e| format!("{}: {e}", entry.display()))
        })?
    };
    let optimized = timings.stage("passes", || embed.optimize());
    let exports = embed.exported_symbols();
    let archive = timings.stage("emit", || {
        request
            .target
            .emit_staticlib(&format!("{}.o", embed.prefix), &optimized, &exports)
    })?;
    let header = embed.c_header();
    let abi_json = request.emit_abi_json.then(|| embed.abi_json());
    let mut beside_paths = vec![header_path.clone()];
    timings
        .stage("write", || -> std::io::Result<()> {
            if let Some(parent) = archive_path.parent()
                && !parent.as_os_str().is_empty()
            {
                std::fs::create_dir_all(parent)?;
            }
            write_executable(&archive_path, &archive, false)?;
            write_executable(&header_path, header.as_bytes(), false)?;
            if let Some(json) = &abi_json {
                let abi_path = header_path.with_extension("abi.json");
                write_executable(&abi_path, json.as_bytes(), false)?;
                beside_paths.push(abi_path);
            }
            if let Some(wit_bytes) = &wit_output {
                let wit_path = header_path.with_extension("wit");
                write_executable(&wit_path, wit_bytes, false)?;
                beside_paths.push(wit_path);
            }
            Ok(())
        })
        .map_err(|e| format!("{}: {e}", archive_path.display()))?;
    Ok((archive_path, beside_paths, false, false))
}

/// Writes the executable, replacing any file already there, and lets the
/// system run it when it is a program for a chip.
fn write_executable(path: &Path, bytes: &[u8], runs: bool) -> std::io::Result<()> {
    if path.is_file() {
        std::fs::remove_file(path)?;
    }
    std::fs::write(path, bytes)?;
    #[cfg(unix)]
    if runs {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o755))?;
    }
    let _ = runs;
    Ok(())
}

/// Starts a built executable with the words it is started with, writing what
/// it prints to `output`. `smith --watch` gives it a socket too, which the
/// program holds at descriptor 3, GPU programs may receive a compute runtime
/// socket at descriptor `GPU_FD`, and window programs may receive a windowing
/// runtime socket at descriptor `WINDOW_FD`.
fn run(
    executable: &Path,
    words: &[OsString],
    cwd: Option<&Path>,
    control: Option<&Control>,
    gpu: Option<&Control>,
    window: Option<&Control>,
    output: std::process::Stdio,
) -> std::io::Result<std::process::Child> {
    let mut command = std::process::Command::new(executable);
    command.args(words).stdout(output);
    if let Some(dir) = cwd {
        command.current_dir(dir);
    }
    if let Ok(exe) = std::env::current_exe() {
        if std::env::var_os("SMITH_BIN").is_none() {
            command.env("SMITH_BIN", &exe);
        }
        if let Some(dir) = exe.parent() {
            let mut paths = vec![dir.to_path_buf()];
            if let Some(existing) = std::env::var_os("PATH") {
                paths.extend(std::env::split_paths(&existing));
            }
            if let Ok(joined) = std::env::join_paths(paths) {
                command.env("PATH", joined);
            }
        }
    }
    if gpu.is_some() {
        command.env("SMITH_GPU_FD", "1");
    } else {
        command.env_remove("SMITH_GPU_FD");
    }
    if window.is_some() {
        command.env("SMITH_WINDOW_FD", "1");
    } else {
        command.env_remove("SMITH_WINDOW_FD");
    }
    #[cfg(unix)]
    if control.is_some() || gpu.is_some() || window.is_some() {
        use std::os::fd::AsRawFd;
        use std::os::unix::process::CommandExt;
        unsafe extern "C" {
            fn dup2(from: i32, to: i32) -> i32;
            fn fcntl(fd: i32, command: i32, argument: i32) -> i32;
        }
        const AT: i32 = 3;
        const GPU_AT: i32 = smith::target::gpu_runtime::GPU_FD;
        const WIN_AT: i32 = smith::target::window_runtime::WINDOW_FD;
        const F_SETFD: i32 = 2;
        let ctrl_from = control.map(|s| s.as_raw_fd());
        let gpu_from = gpu.map(|s| s.as_raw_fd());
        let win_from = window.map(|s| s.as_raw_fd());
        // SAFETY: only `dup2` and `fcntl` are called between the fork and the
        // exec, which is safe there. `dup2` leaves the new descriptor open
        // across the exec, and `fcntl` does it for one that is already there.
        unsafe {
            command.pre_exec(move || {
                if let Some(from) = ctrl_from {
                    if from == AT {
                        fcntl(AT, F_SETFD, 0);
                    } else if dup2(from, AT) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if let Some(from) = gpu_from {
                    if from == GPU_AT {
                        fcntl(GPU_AT, F_SETFD, 0);
                    } else if dup2(from, GPU_AT) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                if let Some(from) = win_from {
                    if from == WIN_AT {
                        fcntl(WIN_AT, F_SETFD, 0);
                    } else if dup2(from, WIN_AT) < 0 {
                        return Err(std::io::Error::last_os_error());
                    }
                }
                Ok(())
            });
        }
    }
    let _ = (control, gpu, window);
    command.spawn()
}

/// The socket `smith --watch` talks to a program on.
#[cfg(unix)]
type Control = std::os::unix::net::UnixStream;
#[cfg(not(unix))]
type Control = ();

/// Runs a built executable with the words it is started with, and exits as it
/// does. Standalone binaries dispatch GPU compute natively in-process (Metal on
/// macOS, Vulkan on Linux/Windows) without any driver thread. When `uses_window`
/// is true and a display session is available, attaches the windowing &
/// presentation runtime on `WINDOW_FD` and serves it on the main thread
/// (required by Cocoa on macOS).
fn run_to_the_end(
    executable: &Path,
    words: &[OsString],
    _uses_gpu: bool,
    uses_window: bool,
) -> Result<ExitCode, String> {
    #[cfg(unix)]
    let win_pair = if uses_window {
        smith::target::window_runtime::try_pair_unix()
    } else {
        None
    };
    #[cfg(not(unix))]
    let win_pair: Option<(Control, ())> = {
        let _ = uses_window;
        None
    };

    let (win_client, win_server) = match win_pair {
        Some((c, s)) => (Some(c), Some(s)),
        None => (None, None),
    };
    let mut child = run(
        executable,
        words,
        None,
        None,
        None,
        win_client.as_ref(),
        std::process::Stdio::inherit(),
    )
    .map_err(|e| format!("{}: {e}", executable.display()))?;
    // Close the parent's copy of the client end immediately so the server sees
    // EOF as soon as the child process exits.
    drop(win_client);
    #[cfg(unix)]
    if let Some(server) = win_server {
        smith::target::window_runtime::serve_stream_native(server);
    }
    #[cfg(not(unix))]
    let _ = win_server;
    let status = child
        .wait()
        .map_err(|e| format!("{}: {e}", executable.display()))?;
    let _ = std::fs::remove_file(".smith-build-report");
    let code = status.code().unwrap_or(1);
    Ok(ExitCode::from(u8::try_from(code).unwrap_or(1)))
}

/// The nearest folder at or above `start` that holds a `project.smith`.
/// When `start` is a file (or does not exist as a directory), discovery starts
/// from its parent directory.
fn find_root_from(start: &Path) -> Option<PathBuf> {
    let start = normalize(&absolute(start));
    let dir = if start.is_dir() {
        start.as_path()
    } else {
        start.parent().unwrap_or(start.as_path())
    };
    dir.ancestors()
        .find(|folder| folder.join("project.smith").is_file())
        .map(Path::to_path_buf)
}

/// The nearest folder at or above this one that holds a `project.smith`.
fn find_root() -> Option<PathBuf> {
    let here = std::env::current_dir().ok()?;
    find_root_from(&here)
}

/// What the `project.smith` of the folder says, or the errors in it as they
/// are printed.
fn tasks_of(root: &Path) -> Result<project::Read, String> {
    let file = root.join("project.smith");
    let source = std::fs::read(&file).map_err(|e| format!("{}: {e}", file.display()))?;
    let text = String::from_utf8_lossy(&source).into_owned();
    project::read(&text).map_err(|errors| {
        let shown = diag::render_with("project.smith", text.as_bytes(), &errors, &|_| text.clone());
        shown.strip_suffix('\n').unwrap_or(&shown).to_string()
    })
}

/// The folder of the nearest `project.smith` and what it says, when it has a
/// task of this name. Otherwise the one reason it has not: there is no
/// `project.smith`, it does not compile, or it has no such task.
fn project_with_task(task: &str) -> Result<(PathBuf, project::Read), String> {
    let Some(root) = find_root() else {
        let here =
            std::env::current_dir().map_or_else(|_| ".".to_string(), |d| d.display().to_string());
        return Err(format!(
            "no project.smith was found in {here} or any folder above it, and `{task}` would be a task of project.smith"
        ));
    };
    let read = tasks_of(&root)?;
    if read.task(task).is_none() {
        let file = root.join("project.smith");
        let names: Vec<&str> = read.tasks.iter().map(|t| t.name.as_str()).collect();
        let has = if names.is_empty() {
            "it has no tasks".to_string()
        } else {
            format!("its tasks are: {}", names.join(", "))
        };
        return Err(format!("{} has no task `{task}`; {has}", file.display()));
    }
    Ok((root, read))
}

/// Builds the executable that starts at a task of `project.smith`, which is
/// named after the package, in the folder that holds the file.
fn build_task(
    task: &str,
    request: &Request,
    timings: &mut Timings,
    reading: &mut Vec<PathBuf>,
) -> Result<(PathBuf, bool, bool), String> {
    let (root, read, program, files) = timings.stage("read", || {
        if let Some(root) = find_root() {
            reading.push(root.join("project.smith"));
        }
        let (root, read) = project_with_task(task)?;
        let found = read.task(task).expect("project_with_task found it");
        let program = found.program();
        let mut files = Files::at(&root)?;
        files
            .written
            .insert("project".to_string(), read.module.clone());
        Ok::<_, String>((root, read, program, files))
    })?;
    let found = read.task(task).expect("project_with_task found it");
    let compiled = smith::compile_project_files_timed(
        program.as_bytes(),
        &files.project(),
        request.target,
        request.map,
        request.watched,
        timings,
    );
    reading.extend(files.paths());
    let built = compiled.map_err(|errors| {
        let errors = found.placed(project::explain(errors));
        let text = files.render("project.smith", program.as_bytes(), &errors);
        text.strip_suffix('\n').unwrap_or(&text).to_string()
    })?;
    let uses_gpu = built.uses_gpu;
    let uses_window = built.uses_window;
    let name = read.package.clone().unwrap_or_else(|| {
        root.file_name()
            .map_or_else(|| "main".to_string(), |n| n.to_string_lossy().into_owned())
    });
    let output = root.join(request.target.executable_name(&name));
    timings
        .stage("write", || {
            write_executable(&output, &built.executable, request.target.is_machine_code())?;
            for (extension, bytes) in &built.beside {
                write_executable(&output.with_extension(extension), bytes, false)?;
            }
            Ok(())
        })
        .map_err(|e: std::io::Error| format!("{}: {e}", output.display()))?;
    Ok((output, uses_gpu, uses_window))
}

/// Builds a task for this machine and runs it with the flags it is given.
fn run_task(task: &str, flags: &[OsString], timings: bool) -> Result<ExitCode, String> {
    let (_, read) = project_with_task(task)?;
    let found = read.task(task).expect("project_with_task found it");
    if let Some(flag) = found.flag_of_smith(flags) {
        return Err(flag_of_smith(&flag, task));
    }
    let target = Target::host().ok_or_else(|| {
        format!(
            "this machine, {}, is not a target",
            Target::host_description()
        )
    })?;
    let request = Request {
        target,
        entry: PathBuf::from("main.smith"),
        output: None,
        root: None,
        task: Some(task.to_string()),
        timings,
        map: false,
        emit_staticlib: false,
        symbol_prefix: None,
        emit_abi_json: false,
        emit_wit: false,
        check_wit: None,
        watched: false,
        report: None,
        words: flags.to_vec(),
    };
    let (executable, uses_gpu, uses_window) = build_with_runtime(&request)?;
    run_to_the_end(&executable, flags, uses_gpu, uses_window)
}

/// The path made absolute by the folder the command runs in.
fn absolute(path: &Path) -> PathBuf {
    std::env::current_dir().map_or_else(|_| path.to_path_buf(), |folder| folder.join(path))
}

/// Lexically normalizes `.` and `..` components without resolving symlinks.
fn normalize(path: &Path) -> PathBuf {
    let mut out = PathBuf::new();
    for comp in path.components() {
        match comp {
            Component::CurDir => {}
            Component::ParentDir => {
                if matches!(out.components().next_back(), Some(Component::Normal(_))) {
                    out.pop();
                } else if !matches!(
                    out.components().next_back(),
                    Some(Component::RootDir | Component::Prefix(_))
                ) {
                    out.push(comp);
                }
            }
            other => out.push(other),
        }
    }
    out
}

/// The normal path segments of `path` below `root`, or empty if `path` is equal
/// to or outside `root`.
fn relative_parts(path: &Path, root: &Path) -> Vec<String> {
    let Ok(relative) = path.strip_prefix(root) else {
        return Vec::new();
    };
    relative
        .components()
        .filter_map(|part| match part {
            Component::Normal(name) => Some(name.to_string_lossy().into_owned()),
            _ => None,
        })
        .collect()
}

/// `smith --watch <command>`: the command again each time a file it read
/// changes.
#[cfg(unix)]
fn watch_command(name: &str, rest: &[OsString], timings: bool) -> Result<ExitCode, String> {
    let mut starter = |executable: &Path, words: &[OsString], control: &Control| {
        run(
            executable,
            words,
            None,
            Some(control),
            None,
            None,
            std::process::Stdio::inherit(),
        )
    };
    match name {
        "build" | "run" => {
            let running = name == "run";
            let mut request = request(rest, running, timings)?;
            request.watched = running;
            if running && Target::host() != Some(request.target) {
                return Err(format!(
                    "smith run runs only programs for this machine, and {} is not its target",
                    request.target.name()
                ));
            }
            let kind = if running {
                watch::Kind::Run {
                    diverge: false,
                    words: request.words.clone(),
                }
            } else {
                watch::Kind::Report
            };
            Ok(watch::watch(kind, &mut starter, || {
                let mut read = Vec::new();
                match build_reading(&request, &mut read) {
                    Ok(path) => watch::Outcome {
                        executable: running.then_some(path),
                        read,
                        ok: true,
                    },
                    Err(message) => {
                        eprintln!("{message}");
                        watch::Outcome {
                            executable: None,
                            read,
                            ok: false,
                        }
                    }
                }
            }))
        }
        "check" => Ok(watch::watch(watch::Kind::Report, &mut starter, || {
            let mut read = Vec::new();
            match check_reading(rest, timings, &mut read) {
                Ok(code) => watch::Outcome {
                    executable: None,
                    read,
                    ok: code == ExitCode::SUCCESS,
                },
                Err(message) => {
                    eprintln!("{message}");
                    watch::Outcome {
                        executable: None,
                        read,
                        ok: false,
                    }
                }
            }
        })),
        "new" | "test" | "fmt" | "vendor" | "hole" | "find" | "deps" | "cost" => {
            Err(format!("smith {name} is not supported yet"))
        }
        task => {
            let (_, read) = project_with_task(task)?;
            let found = read.task(task).expect("project_with_task found it");
            if let Some(flag) = found.flag_of_smith(rest) {
                return Err(flag_of_smith(&flag, task));
            }
            let target = Target::host().ok_or_else(|| {
                format!(
                    "this machine, {}, is not a target",
                    Target::host_description()
                )
            })?;
            let request = Request {
                target,
                entry: PathBuf::from("main.smith"),
                output: None,
                root: None,
                task: Some(task.to_string()),
                timings,
                map: false,
                emit_staticlib: false,
                symbol_prefix: None,
                emit_abi_json: false,
                emit_wit: false,
                check_wit: None,
                watched: true,
                report: None,
                words: rest.to_vec(),
            };
            let kind = watch::Kind::Run {
                diverge: found.diverges(),
                words: rest.to_vec(),
            };
            Ok(watch::watch(kind, &mut starter, || {
                let mut read = Vec::new();
                match build_reading(&request, &mut read) {
                    Ok(path) => watch::Outcome {
                        executable: Some(path),
                        read,
                        ok: true,
                    },
                    Err(message) => {
                        eprintln!("{message}");
                        watch::Outcome {
                            executable: None,
                            read,
                            ok: false,
                        }
                    }
                }
            }))
        }
    }
}

#[cfg(not(unix))]
fn watch_command(_: &str, _: &[OsString], _: bool) -> Result<ExitCode, String> {
    Err("smith --watch is not built for this system yet".to_string())
}
