//! Content-addressed on-disk module cache: warm hits produce byte-identical
//! executables and identical diagnostics, multi-file projects reuse unchanged
//! modules without re-parsing or re-proof-checking them, edits to direct or
//! transitive dependencies invalidate automatically, bounded LRU eviction
//! drops stale compiler builds first and then oldest-used entries, and
//! parallel `smith` processes never corrupt a shared cache.

use std::fs;
use std::path::Path;
use std::process::{Command, Output};
use std::time::{Duration, SystemTime};

use crate::Test;
use crate::clock;
use crate::scratch;

pub const ONCE: &[Test] = &[
    (
        "warm_cache_matches_no_cache_bytes_and_diagnostics",
        warm_cache_matches_no_cache_bytes_and_diagnostics,
    ),
    (
        "multi_file_project_hits_unchanged_module_and_invalidates_on_edit",
        multi_file_project_hits_unchanged_module_and_invalidates_on_edit,
    ),
    (
        "corrupted_cache_entry_falls_back_cleanly",
        corrupted_cache_entry_falls_back_cleanly,
    ),
    (
        "bounded_eviction_removes_stale_builds_then_oldest_mtime",
        bounded_eviction_removes_stale_builds_then_oldest_mtime,
    ),
    (
        "parallel_smith_processes_never_corrupt_shared_cache",
        parallel_smith_processes_never_corrupt_shared_cache,
    ),
    (
        "value_param_templates_preserve_warnings_and_errors_across_cache",
        value_param_templates_preserve_warnings_and_errors_across_cache,
    ),
    (
        "inferred_top_level_values_round_trip_through_module_cache",
        inferred_top_level_values_round_trip_through_module_cache,
    ),
    (
        "non_template_transitive_std_import_hits_entry_cache_and_invalidates",
        non_template_transitive_std_import_hits_entry_cache_and_invalidates,
    ),
    (
        "non_template_fn_invoking_local_template_in_interp_expands",
        non_template_fn_invoking_local_template_in_interp_expands,
    ),
    (
        "std_style_and_component_staticlib_hit_cache_with_identical_bytes",
        std_style_and_component_staticlib_hit_cache_with_identical_bytes,
    ),
    (
        "qualified_template_import_expands_only_when_referenced",
        qualified_template_import_expands_only_when_referenced,
    ),
];

const FIFTY_LINE_PROGRAM: &str = "\
use std.console (Console, print)
use std.fs (Fs, read_text)
use std.int (wrapping_add, saturating_sub)
use std.text (trim, split_once, split_whitespace, hex)

fn summarize(raw: str) -> str <Alloc> {
  cleaned = trim(raw)
  parts = split_whitespace(cleaned)
  mut count: u64 = 0
  loop part in parts {
    match split_once(part, \":\") {
      .some((k, v)) {
        count = wrapping_add(count, k.size)
        count = wrapping_add(count, v.size)
      }
      .none {
        count = wrapping_add(count, part.size)
      }
    }
  }
  \"count={count} hex={hex(count)}\"
}

fn score(a: u64, b: u64, c: u64) -> u64 {
  x = wrapping_add(a, b)
  y = saturating_sub(x, c)
  wrapping_add(y, 1)
}

fn check_label(name: str) -> bool {
  cleaned = trim(name)
  match split_once(cleaned, \"-\") {
    .some((left, right)) { left == \"smith\" and right == \"lang\" }
    .none { false }
  }
}

fn main() <Console, Fs, Alloc> {
  sample = \"  alpha:1 beta:22 gamma:333  \"
  msg = summarize(sample)
  n = score(10, 20, 5)
  ok = check_label(\"  smith-lang  \")
  match read_text(\"/nonexistent_path_for_cache_test\") {
    .ok(text) { print(\"{text}\") }
    .err(e) {
      if ok {
        print(\"{msg} n={n}\")
      } else {
        print(\"no\")
      }
    }
  }
}
";

fn run_smith(dir: &Path, args: &[&str], env: &[(&str, &str)]) -> Output {
    let mut cmd = Command::new(env!("CARGO_BIN_EXE_smith"));
    cmd.current_dir(dir)
        .env_remove("SMITH_NO_CACHE")
        .env_remove("SMITH_CACHE_DIR")
        .env_remove("SMITH_CACHE_MAX_MB")
        .args(args);
    for &(k, v) in env {
        cmd.env(k, v);
    }
    clock::output_within(&mut cmd, true).expect("run smith")
}

fn parse_stage_ms(stderr: &str, stage: &str) -> Option<f64> {
    stderr.lines().find_map(|line| {
        let rest = line.strip_prefix(stage)?.trim();
        let num = rest.strip_suffix("ms")?.trim();
        num.parse::<f64>().ok()
    })
}

fn warm_cache_matches_no_cache_bytes_and_diagnostics() {
    let dir = scratch::path("mod_cache_warm");
    let cache = scratch::path("mod_cache_warm_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    fs::write(dir.join("app.smith"), FIFTY_LINE_PROGRAM).unwrap();

    // 1. Uncached baseline (`SMITH_NO_CACHE=1`).
    let uncached = run_smith(&dir, &["--timings", "build", "app.smith"], &[("SMITH_NO_CACHE", "1")]);
    assert!(
        uncached.status.success(),
        "uncached build failed: {}",
        String::from_utf8_lossy(&uncached.stderr)
    );
    let uncached_bytes = fs::read(dir.join("app")).unwrap();
    let _ = fs::remove_file(dir.join("app"));

    // 2. Cold build populating the cache dir.
    let cold = run_smith(
        &dir,
        &["--timings", "build", "app.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(
        cold.status.success(),
        "cold cached build failed: {}",
        String::from_utf8_lossy(&cold.stderr)
    );
    let cold_bytes = fs::read(dir.join("app")).unwrap();
    assert_eq!(cold_bytes, uncached_bytes, "cold cached bytes must match uncached");
    let _ = fs::remove_file(dir.join("app"));

    // 3. Warm build hitting the cache dir.
    let warm = run_smith(
        &dir,
        &["--timings", "build", "app.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(
        warm.status.success(),
        "warm cached build failed: {}",
        String::from_utf8_lossy(&warm.stderr)
    );
    let warm_bytes = fs::read(dir.join("app")).unwrap();
    assert_eq!(warm_bytes, uncached_bytes, "warm cached bytes must match uncached");

    // Verify timings output is present and no temp files were left behind.
    let warm_out = String::from_utf8_lossy(&warm.stdout);
    let warm_err = String::from_utf8_lossy(&warm.stderr);
    let warm_combined = format!("{warm_out}\n{warm_err}");
    assert!(
        parse_stage_ms(&warm_combined, "check").is_some(),
        "expected `check` timing in output: stdout={warm_out:?} stderr={warm_err:?}"
    );
    let entries: Vec<String> = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        entries.iter().any(|n| n.ends_with(".scache")),
        "expected .scache entries in {cache_str}: {entries:?}"
    );
    assert!(
        entries.iter().all(|n| !n.starts_with(".tmp-")),
        "no .tmp-* files may remain after atomic rename: {entries:?}"
    );

    // 4. Invalid program diagnostics must match identically between no-cache, cold, and warm.
    let bad = "\
use std.text (trim)

fn main() {
  _ = trim(123)
}
";
    fs::write(dir.join("bad.smith"), bad).unwrap();
    let bad_uncached = run_smith(&dir, &["check", "bad.smith"], &[("SMITH_NO_CACHE", "1")]);
    let bad_cold = run_smith(&dir, &["check", "bad.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    let bad_warm = run_smith(&dir, &["check", "bad.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(!bad_uncached.status.success());
    assert!(!bad_cold.status.success());
    assert!(!bad_warm.status.success());
    assert_eq!(bad_cold.stderr, bad_uncached.stderr);
    assert_eq!(bad_warm.stderr, bad_uncached.stderr);
}

fn multi_file_project_hits_unchanged_module_and_invalidates_on_edit() {
    let dir = scratch::path("mod_cache_multi");
    let cache = scratch::path("mod_cache_multi_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    let c_v1 = "\
pub fn base(x: 0..100) -> 0..110 {
  x + 10
}
";
    let a_v1 = "\
use c (base)

pub fn compute(n: 0..50) -> 0..120 {
  base(n) + 1
}
";
    let b_v1 = "\
use std.console (Console, print)
use a (compute)

fn main() <Console, Alloc> {
  print(\"{compute(5)}\")
}
";
    let b_v2 = "\
use std.console (Console, print)
use a (compute)

fn main() <Console, Alloc> {
  print(\"{compute(7)}\")
}
";

    fs::write(dir.join("c.smith"), c_v1).unwrap();
    fs::write(dir.join("a.smith"), a_v1).unwrap();
    fs::write(dir.join("b.smith"), b_v1).unwrap();

    // 1. CLI build populates cache for c, a, b, and std/*.
    let r1 = run_smith(&dir, &["build", "b.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(
        r1.status.success(),
        "initial multi-file build failed: {}",
        String::from_utf8_lossy(&r1.stderr)
    );
    let b1_cached = fs::read(dir.join("b")).unwrap();
    let _ = fs::remove_file(dir.join("b"));

    // 2. Edit ONLY b.smith -> CLI build produces exact same bytes as SMITH_NO_CACHE=1.
    fs::write(dir.join("b.smith"), b_v2).unwrap();
    let r2 = run_smith(&dir, &["build", "b.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(r2.status.success());
    let b2_cached = fs::read(dir.join("b")).unwrap();
    let _ = fs::remove_file(dir.join("b"));

    let r2_nocache = run_smith(&dir, &["build", "b.smith"], &[("SMITH_NO_CACHE", "1")]);
    assert!(r2_nocache.status.success());
    let b2_nocache = fs::read(dir.join("b")).unwrap();
    assert_eq!(b2_cached, b2_nocache);
    assert_ne!(b2_cached, b1_cached);

    // 3. Edit direct dependency a.smith -> must invalidate and match SMITH_NO_CACHE=1.
    let a_v2 = "\
use c (base)

pub fn compute(n: 0..50) -> 0..120 {
  base(n) + 2
}
";
    fs::write(dir.join("a.smith"), a_v2).unwrap();
    let r3 = run_smith(&dir, &["build", "b.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(r3.status.success());
    let b3_cached = fs::read(dir.join("b")).unwrap();
    let _ = fs::remove_file(dir.join("b"));
    let r3_nocache = run_smith(&dir, &["build", "b.smith"], &[("SMITH_NO_CACHE", "1")]);
    assert!(r3_nocache.status.success());
    let b3_nocache = fs::read(dir.join("b")).unwrap();
    assert_eq!(b3_cached, b3_nocache);
    assert_ne!(b3_cached, b2_cached);

    // 4. Edit transitive dependency c.smith -> must invalidate a.smith and b.smith too.
    let c_v2 = "\
pub fn base(x: 0..100) -> 0..110 {
  x + 5
}
";
    fs::write(dir.join("c.smith"), c_v2).unwrap();
    let r4 = run_smith(&dir, &["build", "b.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(r4.status.success());
    let b4_cached = fs::read(dir.join("b")).unwrap();
    let _ = fs::remove_file(dir.join("b"));
    let r4_nocache = run_smith(&dir, &["build", "b.smith"], &[("SMITH_NO_CACHE", "1")]);
    assert!(r4_nocache.status.success());
    let b4_nocache = fs::read(dir.join("b")).unwrap();
    assert_eq!(b4_cached, b4_nocache);
    assert_ne!(b4_cached, b3_cached);

    // 5. In-process check: verify unchanged user module hits cache without re-parsing
    //    or re-proof-checking when only the entry module changes.
    let files = |name: &str| match name {
        "cache_leaf_u" => Some("pub fn leaf(x: 0..100) -> 0..110 { x + 3 }\n".to_string()),
        "cache_mid_u" => {
            Some("use cache_leaf_u (leaf)\npub fn mid(n: 0..50) -> 0..120 { leaf(n) + 1 }\n".to_string())
        }
        _ => None,
    };
    let project = smith::Project {
        files: &files,
        entry: Some("cache_entry_u"),
    };
    let entry_v1 = b"use cache_mid_u (mid)\nfn main() { _ = mid(10) }\n";
    let entry_v2 = b"use cache_mid_u (mid)\nfn main() { _ = mid(11) }\n";

    let inproc_cache = scratch::path("mod_cache_multi_inproc");
    fs::create_dir_all(&inproc_cache).unwrap();
    smith::cache::with_dir(inproc_cache, || {
        smith::check_project_timed(entry_v1, &project, &mut smith::timings::Timings::new())
            .expect("entry_v1 checks");
        let before = smith::cache::stats();
        smith::check_project_timed(entry_v2, &project, &mut smith::timings::Timings::new())
            .expect("entry_v2 checks");
        let after = smith::cache::stats();

        assert!(
            after.user_module_hits >= before.user_module_hits + 2,
            "editing only entry must hit user module cache for both cache_mid_u and cache_leaf_u: before={before:?}, after={after:?}"
        );
        assert_eq!(
            after.user_module_parses, before.user_module_parses,
            "unchanged user modules must not be re-parsed when only entry changes: before={before:?}, after={after:?}"
        );
        assert!(
            after.proof_skips > before.proof_skips,
            "verified spans in cache-hit user modules must skip proof re-checking: before={before:?}, after={after:?}"
        );
    });
}

fn corrupted_cache_entry_falls_back_cleanly() {
    let dir = scratch::path("mod_cache_corrupt");
    let cache = scratch::path("mod_cache_corrupt_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    fs::write(
        dir.join("prog.smith"),
        "use std.console (Console, print)\nfn main() <Console, Alloc> { print(\"ok\") }\n",
    )
    .unwrap();

    let uncached = run_smith(&dir, &["build", "prog.smith"], &[("SMITH_NO_CACHE", "1")]);
    assert!(uncached.status.success());
    let expected = fs::read(dir.join("prog")).unwrap();
    let _ = fs::remove_file(dir.join("prog"));

    // Populate cache.
    let cold = run_smith(&dir, &["build", "prog.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(cold.status.success());
    let _ = fs::remove_file(dir.join("prog"));

    // Corrupt every .scache file on disk.
    for entry in fs::read_dir(&cache).unwrap().flatten() {
        let p = entry.path();
        if p.extension().is_some_and(|e| e == "scache") {
            let mut bytes = fs::read(&p).unwrap();
            if let Some(last) = bytes.last_mut() {
                *last ^= 0xff;
            }
            fs::write(&p, bytes).unwrap();
        }
    }

    // Rebuilding must transparently recover and emit byte-identical output.
    let recovered = run_smith(&dir, &["build", "prog.smith"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(
        recovered.status.success(),
        "build failed on corrupted cache: {}",
        String::from_utf8_lossy(&recovered.stderr)
    );
    assert_eq!(fs::read(dir.join("prog")).unwrap(), expected);
}

fn bounded_eviction_removes_stale_builds_then_oldest_mtime() {
    let dir = scratch::path("mod_cache_evict");
    let cache = scratch::path("mod_cache_evict_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    fs::write(
        dir.join("tiny.smith"),
        "use std.console (Console, print)\nfn main() <Console> { print(\"hi\") }\n",
    )
    .unwrap();

    // Run once to discover the current compiler build tag prefix from a real cache file.
    let seed = run_smith(
        &dir,
        &["check", "tiny.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(
        seed.status.success(),
        "seed check failed: {}",
        String::from_utf8_lossy(&seed.stderr)
    );
    let real_name = fs::read_dir(&cache)
        .unwrap()
        .flatten()
        .find_map(|e| {
            let n = e.file_name().to_string_lossy().into_owned();
            n.ends_with(".scache").then_some(n)
        })
        .expect("at least one .scache file");
    let build_tag = real_name.split('-').nth(1).expect("build tag").to_string();

    // Seed 1.6 MB of dummy entries:
    //  1) stale compiler build (600 KB, newest mtime) -> MUST be evicted first
    //  2) current build, old mtime (500 KB)           -> MUST be evicted second
    //  3) current build, newer mtime (500 KB)         -> MUST survive (down to <= 75% of 1 MB)
    let stale = cache.join("c-0000000000000000-1111111111111111.scache");
    let old_cur = cache.join(format!("c-{build_tag}-2222222222222222.scache"));
    let new_cur = cache.join(format!("c-{build_tag}-3333333333333333.scache"));
    fs::write(&stale, vec![0u8; 600 * 1024]).unwrap();
    fs::write(&old_cur, vec![0u8; 500 * 1024]).unwrap();
    fs::write(&new_cur, vec![0u8; 500 * 1024]).unwrap();

    let now = SystemTime::now();
    fs::OpenOptions::new()
        .write(true)
        .open(&old_cur)
        .unwrap()
        .set_modified(now - Duration::from_secs(7200))
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&new_cur)
        .unwrap()
        .set_modified(now - Duration::from_secs(60))
        .unwrap();
    fs::OpenOptions::new()
        .write(true)
        .open(&stale)
        .unwrap()
        .set_modified(now)
        .unwrap();

    // Write a slightly different program to force a new cache write + eviction under 1 MB cap.
    fs::write(
        dir.join("tiny2.smith"),
        "use std.console (Console, print)\nfn main() <Console> { print(\"hi2\") }\n",
    )
    .unwrap();
    let res = run_smith(
        &dir,
        &["check", "tiny2.smith"],
        &[("SMITH_CACHE_DIR", cache_str), ("SMITH_CACHE_MAX_MB", "1")],
    );
    assert!(
        res.status.success(),
        "tiny2 check failed: {}",
        String::from_utf8_lossy(&res.stderr)
    );

    assert!(
        !stale.exists(),
        "stale compiler-version entry must be evicted first"
    );
    assert!(
        !old_cur.exists(),
        "oldest-used current-build entry must be evicted when still over target"
    );
    assert!(
        new_cur.exists(),
        "newer current-build entry should remain within the 75% target"
    );

    let total: u64 = fs::read_dir(&cache)
        .unwrap()
        .flatten()
        .filter(|e| e.file_name().to_string_lossy().ends_with(".scache"))
        .map(|e| e.metadata().unwrap().len())
        .sum();
    assert!(
        total <= 1024 * 1024,
        "cache size {total} must stay within SMITH_CACHE_MAX_MB=1"
    );
}

fn parallel_smith_processes_never_corrupt_shared_cache() {
    let dir = scratch::path("mod_cache_parallel");
    let cache = scratch::path("mod_cache_parallel_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    let prog_a = "\
use std.console (Console, print)
use std.text (trim)
fn main() <Console> { print(trim(\"  alpha  \")) }
";
    let prog_b = "\
use std.console (Console, print)
use std.int (wrapping_add)
fn main() <Console, Alloc> { print(\"{wrapping_add(20, 22)}\") }
";
    // Each child builds in its own directory so output executable paths don't collide,
    // while all 4 share the exact same `SMITH_CACHE_DIR`.
    let mut dirs = Vec::new();
    for i in 0..4 {
        let sub = dir.join(format!("p{i}"));
        fs::create_dir_all(&sub).unwrap();
        let src = if i % 2 == 0 { prog_a } else { prog_b };
        fs::write(sub.join("app.smith"), src).unwrap();
        dirs.push(sub);
    }

    // Reference uncached binaries.
    let ref_a_dir = dir.join("ref_a");
    let ref_b_dir = dir.join("ref_b");
    fs::create_dir_all(&ref_a_dir).unwrap();
    fs::create_dir_all(&ref_b_dir).unwrap();
    fs::write(ref_a_dir.join("app.smith"), prog_a).unwrap();
    fs::write(ref_b_dir.join("app.smith"), prog_b).unwrap();
    assert!(
        run_smith(
            &ref_a_dir,
            &["build", "app.smith"],
            &[("SMITH_NO_CACHE", "1")]
        )
        .status
        .success()
    );
    assert!(
        run_smith(
            &ref_b_dir,
            &["build", "app.smith"],
            &[("SMITH_NO_CACHE", "1")]
        )
        .status
        .success()
    );
    let expected_a = fs::read(ref_a_dir.join("app")).unwrap();
    let expected_b = fs::read(ref_b_dir.join("app")).unwrap();

    // Launch all 4 processes concurrently without spawning Rust threads.
    let mut children = Vec::new();
    for sub in &dirs {
        let child = Command::new(env!("CARGO_BIN_EXE_smith"))
            .current_dir(sub)
            .env_remove("SMITH_NO_CACHE")
            .env("SMITH_CACHE_DIR", cache_str)
            .args(["build", "app.smith"])
            .stdout(std::process::Stdio::piped())
            .stderr(std::process::Stdio::piped())
            .spawn()
            .expect("spawn smith");
        clock::progressed();
        children.push(child);
    }

    for (i, child) in children.into_iter().enumerate() {
        let out = child.wait_with_output().expect("wait smith");
        clock::progressed();
        assert!(
            out.status.success(),
            "parallel smith #{i} failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        let built = fs::read(dirs[i].join("app")).unwrap();
        let expected = if i % 2 == 0 { &expected_a } else { &expected_b };
        assert_eq!(&built, expected, "parallel smith #{i} bytes diverged");
    }

    for entry in fs::read_dir(&cache).unwrap().flatten() {
        let name = entry.file_name().to_string_lossy().into_owned();
        assert!(
            !name.starts_with(".tmp-"),
            "leftover temp file in shared cache: {name}"
        );
    }
}

fn value_param_templates_preserve_warnings_and_errors_across_cache() {
    let dir = scratch::path("mod_cache_values");
    let cache = scratch::path("mod_cache_values_dir");
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    // 1. Valid inferred `[n: Nat]` template: must produce zero spurious dead-code
    //    warnings on `smith check` and byte-identical binaries across uncached, cold,
    //    and warm builds.
    let valid = "\
use std.console (Console, print)

struct Box[n: Nat] { at: 0..n }

fn size[n: Nat](b: Box[n]) -> Nat { n }

fn main() <Console, Alloc> {
  b: Box[8] = Box(at: 3)
  print(\"{size(b)}\")
}
";
    fs::write(dir.join("valid_val.smith"), valid).unwrap();

    let chk_uncached = run_smith(
        &dir,
        &["check", "valid_val.smith"],
        &[("SMITH_NO_CACHE", "1")],
    );
    let chk_cold = run_smith(
        &dir,
        &["check", "valid_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    let chk_warm = run_smith(
        &dir,
        &["check", "valid_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(
        chk_uncached.status.success(),
        "uncached check failed: {}",
        String::from_utf8_lossy(&chk_uncached.stderr)
    );
    assert!(
        chk_cold.status.success(),
        "cold check failed: {}",
        String::from_utf8_lossy(&chk_cold.stderr)
    );
    assert!(
        chk_warm.status.success(),
        "warm check must not emit spurious unused warnings: {}",
        String::from_utf8_lossy(&chk_warm.stderr)
    );
    assert_eq!(chk_cold.stderr, chk_uncached.stderr);
    assert_eq!(chk_warm.stderr, chk_uncached.stderr);

    let bld_uncached = run_smith(
        &dir,
        &["build", "valid_val.smith"],
        &[("SMITH_NO_CACHE", "1")],
    );
    assert!(bld_uncached.status.success());
    let expected_bytes = fs::read(dir.join("valid_val")).unwrap();
    let _ = fs::remove_file(dir.join("valid_val"));

    let bld_cold = run_smith(
        &dir,
        &["build", "valid_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(bld_cold.status.success());
    assert_eq!(fs::read(dir.join("valid_val")).unwrap(), expected_bytes);
    let _ = fs::remove_file(dir.join("valid_val"));

    let bld_warm = run_smith(
        &dir,
        &["build", "valid_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(bld_warm.status.success());
    assert_eq!(fs::read(dir.join("valid_val")).unwrap(), expected_bytes);

    // 2. Invalid inferred `[n: Nat]` template: must preserve `, with \`n\` as 8`
    //    and exact diagnostics across uncached, cold, and warm runs.
    let invalid = "\
struct Box[n: Nat] { at: 0..n }

fn under[n: Nat](b: Box[n]) -> 0..5 { n }

fn main() {
  b: Box[8] = Box(at: 0)
  _ = under(b)
}
";
    fs::write(dir.join("bad_val.smith"), invalid).unwrap();

    let err_uncached = run_smith(
        &dir,
        &["check", "bad_val.smith"],
        &[("SMITH_NO_CACHE", "1")],
    );
    let err_cold = run_smith(
        &dir,
        &["check", "bad_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    let err_warm = run_smith(
        &dir,
        &["check", "bad_val.smith"],
        &[("SMITH_CACHE_DIR", cache_str)],
    );
    assert!(!err_uncached.status.success());
    assert!(!err_cold.status.success());
    assert!(!err_warm.status.success());
    let warm_stderr = String::from_utf8_lossy(&err_warm.stderr);
    assert!(
        warm_stderr.contains("with `n` as 8"),
        "expected value-parameter instantiation note in warm stderr: {warm_stderr}"
    );
    assert_eq!(err_cold.stderr, err_uncached.stderr);
    assert_eq!(err_warm.stderr, err_uncached.stderr);
}

fn inferred_top_level_values_round_trip_through_module_cache() {
    let dir = scratch::path("mod_cache_inferred_top_values");
    let cache = scratch::path("mod_cache_inferred_top_values_dir");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    fs::write(
        dir.join("project.smith"),
        "use std.project (Package)\n\npackage = Package(name: \"calc\")\n",
    )
    .unwrap();
    fs::write(
        dir.join("config.smith"),
        "pub max_size = 1024\npub label = \"ok\"\n",
    )
    .unwrap();
    fs::write(
        dir.join("main.smith"),
        "\
use config (max_size, label)
use std.console (Console, print)

fn main() <Console, Alloc> {
  print(\"{label} {max_size}\")
}
",
    )
    .unwrap();

    let run_cold = run_smith(&dir, &["run"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(
        run_cold.status.success(),
        "cold run failed: {}",
        String::from_utf8_lossy(&run_cold.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_cold.stdout), "ok 1024\n");

    let run_warm = run_smith(&dir, &["run"], &[("SMITH_CACHE_DIR", cache_str)]);
    assert!(
        run_warm.status.success(),
        "warm run failed: {}",
        String::from_utf8_lossy(&run_warm.stderr)
    );
    assert_eq!(String::from_utf8_lossy(&run_warm.stdout), "ok 1024\n");
}

fn non_template_transitive_std_import_hits_entry_cache_and_invalidates() {
    let cache = scratch::path("mod_cache_std_sql_entry_hit");
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&cache).unwrap();

    // `std.sql` imports non-template items from `std.fetch`, which defines
    // value-parameterized templates (`Body[most: Nat]`, `Response[most: Nat]`).
    // Importing `std.sql` must not force `values::active()`, so the entry-level
    // cache must hit on warm checks and invalidate cleanly on edits.
    let v1 = br#"use std.console (Console, print)
use std.sql (Table, table)

struct Item {
  id: Int
}

fn main() <Console> {
  items: Table[Item] = table("items")
  print(items.name)
}
"#;
    let v2_err = br#"use std.console (Console, print)
use std.sql (Table, table)

struct Item {
  id: Int
}

fn main() <Console> {
  items: Table[Item] = table(123)
  print(items.name)
}
"#;
    let template_user = br#"use std.fetch (Body)

fn empty_body() -> Body[16] {
  Body(bytes: [])
}

fn main() {
  _ = empty_body()
}
"#;

    smith::cache::with_dir(cache.clone(), || {
        let before = smith::cache::stats();
        let cold = smith::check(v1).expect("v1 cold check should succeed");
        assert!(cold.is_empty(), "unexpected warnings: {cold:?}");
        let after_cold = smith::cache::stats();
        assert_eq!(
            after_cold.entry_misses,
            before.entry_misses + 1,
            "cold check should miss entry cache"
        );

        let warm = smith::check(v1).expect("v1 warm check should succeed");
        assert!(warm.is_empty(), "unexpected warnings: {warm:?}");
        let after_warm = smith::cache::stats();
        assert_eq!(
            after_warm.entry_hits,
            after_cold.entry_hits + 1,
            "warm check of std.sql program must hit entry cache"
        );

        let edited = smith::check(v2_err);
        assert!(edited.is_err(), "edited invalid source must invalidate cache");
        let after_edit = smith::cache::stats();
        assert_eq!(
            after_edit.entry_misses,
            after_warm.entry_misses + 1,
            "edited source must miss entry cache"
        );

        let tpl = smith::check(template_user).expect("direct template import must still check");
        assert!(tpl.is_empty(), "unexpected warnings: {tpl:?}");
    });
}

fn non_template_fn_invoking_local_template_in_interp_expands() {
    let helper = "\
fn make[n: Nat]() -> Nat {
  n
}

pub fn label() -> str <Alloc> {
  \"n={make[4]()}\"
}
";
    let main_src = br#"use helper (label)
use std.console (Console, print)

fn main() <Console, Alloc> {
  print(label())
}
"#;
    let program = smith::lower_project(main_src, &[("helper", helper)])
        .expect("non-template fn invoking local template inside interp must compile");
    let out = smith::scalar::run(&program);
    assert_eq!(out.status, 0);
    assert_eq!(String::from_utf8(out.stdout).unwrap(), "n=4\n");
}

fn std_style_and_component_staticlib_hit_cache_with_identical_bytes() {
    let dir = scratch::path("mod_cache_std_style_comp");
    let cache = scratch::path("mod_cache_std_style_comp_dir");
    let _ = fs::remove_dir_all(&dir);
    let _ = fs::remove_dir_all(&cache);
    fs::create_dir_all(&dir).unwrap();
    fs::create_dir_all(&cache).unwrap();
    let cache_str = cache.to_str().unwrap();

    let comp_src = "\
use std.sql
use std.json (encode)
use std.html (div, p, render, text)
use std.style (rgb, px)
use std.text (trim)

pub fn handle(input: str) -> str <Alloc> {
  page = render() {
    div() {
      p() { text(trim(input)) }
    }
  }
  j = encode(\"ok\")
  c = rgb(10, 20, 30)
  l = px(12.0)
  v = sql.Value.text(\"hi\")
  _ = page
  _ = j
  _ = c
  _ = l
  _ = v
  \"done\"
}
";
    fs::write(dir.join("mod_a.smith"), comp_src).unwrap();

    // 1. Uncached baseline (`SMITH_NO_CACHE=1`).
    let run_staticlib = |sub: &str, env: &[(&str, &str)]| -> (Vec<u8>, Vec<u8>) {
        let out_dir = dir.join(sub);
        fs::create_dir_all(&out_dir).unwrap();
        let a_path = out_dir.join("libmod_a.a");
        let h_path = out_dir.join("mod_a.h");
        let out = run_smith(
            &dir,
            &[
                "build",
                "--emit",
                "staticlib",
                "mod_a.smith",
                "-o",
                a_path.to_str().unwrap(),
            ],
            env,
        );
        assert!(
            out.status.success(),
            "{sub} staticlib failed: {}",
            String::from_utf8_lossy(&out.stderr)
        );
        (fs::read(&a_path).unwrap(), fs::read(&h_path).unwrap())
    };

    let (expected_a, expected_h) = run_staticlib("nocache", &[("SMITH_NO_CACHE", "1")]);

    // 2. Cold cache build.
    let (cold_a, cold_h) = run_staticlib("cold", &[("SMITH_CACHE_DIR", cache_str)]);
    assert_eq!(cold_a, expected_a);
    assert_eq!(cold_h, expected_h);

    // Verify both entry (`c-*`) and stdlib (`s-*`) cache files were written.
    let entries: Vec<String> = fs::read_dir(&cache)
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    assert!(
        entries
            .iter()
            .any(|n| n.starts_with("c-") && n.ends_with(".scache")),
        "component staticlib with std.style must populate entry cache: {entries:?}"
    );
    assert!(
        entries
            .iter()
            .any(|n| n.starts_with("s-") && n.ends_with(".scache")),
        "stdlib pieces must populate std cache: {entries:?}"
    );

    // 3. Warm cache build must produce byte-identical archive and header.
    let (warm_a, warm_h) = run_staticlib("warm", &[("SMITH_CACHE_DIR", cache_str)]);
    assert_eq!(warm_a, expected_a);
    assert_eq!(warm_h, expected_h);

    // 4. Corrupt every `.scache` file and verify clean fallback + identical output.
    for entry in fs::read_dir(&cache).unwrap() {
        let path = entry.unwrap().path();
        if path.extension().is_some_and(|e| e == "scache") {
            fs::write(&path, b"corrupted").unwrap();
        }
    }
    let (recovered_a, recovered_h) = run_staticlib("recovered", &[("SMITH_CACHE_DIR", cache_str)]);
    assert_eq!(recovered_a, expected_a);
    assert_eq!(recovered_h, expected_h);

    // 5. In-process check of a program importing `std.style` (which uses
    //    `use std.view` qualified) must hit the entry cache on warm runs.
    let style_prog = br#"use std.style (rgb, px)

fn main() {
  c = rgb(1, 2, 3)
  l = px(8.0)
  _ = c
  _ = l
}
"#;
    let inproc_cache = scratch::path("mod_cache_std_style_inproc");
    let _ = fs::remove_dir_all(&inproc_cache);
    fs::create_dir_all(&inproc_cache).unwrap();
    smith::cache::with_dir(inproc_cache, || {
        let before = smith::cache::stats();
        smith::check(style_prog).expect("cold std.style check");
        let after_cold = smith::cache::stats();
        assert_eq!(after_cold.entry_misses, before.entry_misses + 1);
        smith::check(style_prog).expect("warm std.style check");
        let after_warm = smith::cache::stats();
        assert_eq!(
            after_warm.entry_hits,
            after_cold.entry_hits + 1,
            "warm check of std.style program must hit entry cache"
        );
    });
}

fn qualified_template_import_expands_only_when_referenced() {
    let helper = "\
pub fn make[n: Nat]() -> Nat {
  n
}

pub fn plain() -> Nat {
  7
}
";
    let plain_main = br#"use helper
use std.console (Console, print)

fn main() <Console, Alloc> {
  print("{helper.plain()}")
}
"#;
    let qual_main = br#"use helper
use std.console (Console, print)

fn main() <Console, Alloc> {
  print("{helper.make[5]()}")
}
"#;
    let aliased_main = br#"use helper as h
use std.console (Console, print)

fn main() <Console, Alloc> {
  print("{h.make[9]()}")
}
"#;

    let p_plain = smith::lower_project(plain_main, &[("helper", helper)]).expect("plain lowers");
    assert_eq!(
        String::from_utf8(smith::scalar::run(&p_plain).stdout).unwrap(),
        "7\n"
    );

    let p_qual = smith::lower_project(qual_main, &[("helper", helper)]).expect("qual lowers");
    assert_eq!(
        String::from_utf8(smith::scalar::run(&p_qual).stdout).unwrap(),
        "5\n"
    );

    let p_alias =
        smith::lower_project(aliased_main, &[("helper", helper)]).expect("aliased lowers");
    assert_eq!(
        String::from_utf8(smith::scalar::run(&p_alias).stdout).unwrap(),
        "9\n"
    );
}



