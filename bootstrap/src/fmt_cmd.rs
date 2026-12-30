//! `smith fmt [--check] [<path>...]`: canonical code formatter for `.smith` files.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::process::ExitCode;

use smith::diag;

use crate::{USAGE, flag_of_smith, text};

/// Directory names skipped when recursively discovering `.smith` files.
const SKIP_DIRS: &[&str] = &["target", "node_modules"];

pub fn run(args: &[OsString]) -> Result<ExitCode, String> {
    let mut check = false;
    let mut paths: Vec<PathBuf> = Vec::new();

    for arg in args {
        let arg = text(arg)?;
        if arg == "--timings" || arg == "--watch" {
            return Err(flag_of_smith(arg, "fmt"));
        } else if arg == "--check" {
            if check {
                return Err("`--check` is given twice".to_string());
            }
            check = true;
        } else if arg.starts_with('-') {
            return Err(format!("unknown flag `{arg}`\n{USAGE}"));
        } else {
            paths.push(PathBuf::from(arg));
        }
    }

    if paths.is_empty() {
        paths.push(PathBuf::from("."));
    }

    let mut files: Vec<PathBuf> = Vec::new();
    for path in &paths {
        collect_smith_files(path, &mut files)?;
    }
    files.sort();
    files.dedup();

    let mut unformatted: Vec<PathBuf> = Vec::new();
    let mut had_error = false;

    for file in &files {
        let bytes = std::fs::read(file).map_err(|e| format!("{}: {e}", file.display()))?;
        match smith::fmt::format(&bytes) {
            Ok(formatted) => {
                if formatted.as_bytes() != bytes.as_slice() {
                    if check {
                        unformatted.push(file.clone());
                    } else {
                        std::fs::write(file, formatted.as_bytes())
                            .map_err(|e| format!("{}: {e}", file.display()))?;
                    }
                }
            }
            Err(errors) => {
                let display_bytes = match std::str::from_utf8(&bytes) {
                    Ok(s) if s.contains('\r') => smith::fmt::normalize_line_endings(s).into_bytes(),
                    _ => bytes,
                };
                let report = diag::render(&file.to_string_lossy(), &display_bytes, &errors);
                eprint!("{report}");
                had_error = true;
            }
        }
    }

    if check {
        for path in &unformatted {
            println!("{}", path.display());
        }
    }

    if had_error || !unformatted.is_empty() {
        Ok(ExitCode::FAILURE)
    } else {
        Ok(ExitCode::SUCCESS)
    }
}

fn collect_smith_files(path: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let meta = std::fs::metadata(path).map_err(|e| format!("{}: {e}", path.display()))?;
    if meta.is_file() {
        out.push(path.to_path_buf());
        return Ok(());
    }
    if meta.is_dir() {
        walk_dir(path, out)?;
        return Ok(());
    }
    Err(format!("{}: not a file or directory", path.display()))
}

fn walk_dir(dir: &Path, out: &mut Vec<PathBuf>) -> Result<(), String> {
    let mut entries: Vec<PathBuf> = std::fs::read_dir(dir)
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .collect::<Result<Vec<_>, _>>()
        .map_err(|e| format!("{}: {e}", dir.display()))?
        .into_iter()
        .map(|entry| entry.path())
        .collect();
    entries.sort();

    for path in entries {
        let meta =
            std::fs::symlink_metadata(&path).map_err(|e| format!("{}: {e}", path.display()))?;
        if meta.is_dir() {
            if should_skip_dir(&path) {
                continue;
            }
            walk_dir(&path, out)?;
        } else if meta.is_file() && path.extension().and_then(|e| e.to_str()) == Some("smith") {
            out.push(path);
        }
    }
    Ok(())
}

fn should_skip_dir(path: &Path) -> bool {
    let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
        return false;
    };
    name.starts_with('.') || SKIP_DIRS.contains(&name)
}
