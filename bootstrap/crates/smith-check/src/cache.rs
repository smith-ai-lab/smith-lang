//! Content-addressed on-disk module cache for `std/` and user `.smith` modules.
//!
//! Every cache entry is Merkle-keyed by the compiler build fingerprint
//! (`SMITH_BUILD_ID`, computed at build time from all compiler and `std/`
//! sources), the module's source bytes, and the sorted `(dep_name, dep_key)`
//! Merkle keys of its dependencies. Writes go through a unique temporary file
//! in the cache directory followed by an atomic `rename`, and an opportunistic
//! bounded LRU pass trims stale compiler-version entries first and then the
//! oldest-used entries by `mtime` down to 75% of `SMITH_CACHE_MAX_MB`.
//!
//! Caching is strictly best-effort: I/O failures, corrupted files, or
//! concurrent evictions are treated as cache misses and never fail a build.

use std::cell::Cell;
use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};
use std::time::{Duration, SystemTime};

use crate::check::Checked;
use crate::diag::{Error, Pos};

pub(crate) use smith_syntax::ast_codec;
use smith_syntax::codec;
pub(crate) mod scalar_codec;
pub(crate) use smith_scalar::sha256;

pub(crate) use ast_codec::{CachedPreludeDisk, CachedStdDisk, CachedUserModule};
pub use sha256::Sha256;

/// On-disk envelope magic + format version. Bump whenever the wire format
/// changes incompatibly.
const MAGIC: &[u8; 8] = b"SMCACH06";

/// Default maximum cache size in megabytes.
const DEFAULT_MAX_MB: u64 = 256;

/// Only refresh a cache file's `mtime` on hit when it is older than this
/// threshold, avoiding write syscalls on hot builds.
const TOUCH_THRESHOLD: Duration = Duration::from_secs(60);

/// Orphaned `.tmp-*` files older than this are swept during eviction.
const STALE_TMP_AGE: Duration = Duration::from_secs(600);

/// Default compile-time SHA-256 fingerprint of `smith-check`, `smith-syntax`,
/// `smith-scalar`, and `std/` sources.
const DEFAULT_BUILD_ID: &str = env!("SMITH_CHECK_BUILD_ID");

static OVERRIDE_BUILD_ID: std::sync::OnceLock<&'static str> = std::sync::OnceLock::new();

/// Registers the outer compiler's full `SMITH_BUILD_ID` (no-op if already set).
#[inline]
pub fn set_build_id(id: &'static str) {
    let _ = OVERRIDE_BUILD_ID.set(id);
}

/// Active SHA-256 build fingerprint embedded in cache keys and filenames.
#[inline]
pub fn build_id() -> &'static str {
    OVERRIDE_BUILD_ID.get().copied().unwrap_or(DEFAULT_BUILD_ID)
}

/// First 16 hex characters of `build_id()`, embedded in cache filenames so
/// entries from older compiler builds are identified without opening them.
#[inline]
pub(crate) fn build_id_short() -> &'static str {
    let id = build_id();
    let end = id.len().min(16);
    &id[..end]
}

/// Process-wide cache telemetry counters, used by tests to verify cache hits
/// and that unchanged modules are neither re-parsed nor re-proof-checked.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stats {
    pub entry_hits: usize,
    pub entry_misses: usize,
    pub user_module_hits: usize,
    pub user_module_misses: usize,
    pub user_module_parses: usize,
    pub std_module_hits: usize,
    pub std_module_misses: usize,
    pub prelude_hits: usize,
    pub prelude_misses: usize,
    pub proof_skips: usize,
}

thread_local! {
    static ENTRY_HITS: Cell<usize> = const { Cell::new(0) };
    static ENTRY_MISSES: Cell<usize> = const { Cell::new(0) };
    static USER_MODULE_HITS: Cell<usize> = const { Cell::new(0) };
    static USER_MODULE_MISSES: Cell<usize> = const { Cell::new(0) };
    static USER_MODULE_PARSES: Cell<usize> = const { Cell::new(0) };
    static STD_MODULE_HITS: Cell<usize> = const { Cell::new(0) };
    static STD_MODULE_MISSES: Cell<usize> = const { Cell::new(0) };
    static PRELUDE_HITS: Cell<usize> = const { Cell::new(0) };
    static PRELUDE_MISSES: Cell<usize> = const { Cell::new(0) };
    static PROOF_SKIPS: Cell<usize> = const { Cell::new(0) };
}

static TMP_COUNTER: AtomicU64 = AtomicU64::new(0);
static FIRST_TRIM: std::sync::atomic::AtomicBool = std::sync::atomic::AtomicBool::new(false);
static WRITTEN_SINCE_TRIM: AtomicU64 = AtomicU64::new(0);

/// Returns a snapshot of the current thread's module cache counters.
pub fn stats() -> Stats {
    Stats {
        entry_hits: ENTRY_HITS.get(),
        entry_misses: ENTRY_MISSES.get(),
        user_module_hits: USER_MODULE_HITS.get(),
        user_module_misses: USER_MODULE_MISSES.get(),
        user_module_parses: USER_MODULE_PARSES.get(),
        std_module_hits: STD_MODULE_HITS.get(),
        std_module_misses: STD_MODULE_MISSES.get(),
        prelude_hits: PRELUDE_HITS.get(),
        prelude_misses: PRELUDE_MISSES.get(),
        proof_skips: PROOF_SKIPS.get(),
    }
}

pub(crate) fn record_user_module_parse() {
    USER_MODULE_PARSES.set(USER_MODULE_PARSES.get() + 1);
}

pub(crate) fn record_proof_skip() {
    PROOF_SKIPS.set(PROOF_SKIPS.get() + 1);
}

thread_local! {
    static OVERRIDE_DIR: std::cell::RefCell<Option<PathBuf>> = const { std::cell::RefCell::new(None) };
}

/// Runs `f` on the current thread with the on-disk cache enabled at `dir`,
/// overriding `SMITH_NO_CACHE` and `SMITH_CACHE_DIR` for this thread only.
pub fn with_dir<T>(dir: PathBuf, f: impl FnOnce() -> T) -> T {
    struct Guard(Option<PathBuf>);
    impl Drop for Guard {
        fn drop(&mut self) {
            OVERRIDE_DIR.with(|slot| *slot.borrow_mut() = self.0.take());
        }
    }
    let prev = OVERRIDE_DIR.with(|slot| slot.borrow_mut().replace(dir));
    let _guard = Guard(prev);
    f()
}

/// Whether caching is disabled via `SMITH_NO_CACHE=1`.
pub(crate) fn is_disabled() -> bool {
    if OVERRIDE_DIR.with(|slot| slot.borrow().is_some()) {
        return false;
    }
    std::env::var_os("SMITH_NO_CACHE").is_some_and(|v| v == "1")
}

/// Resolves the on-disk cache directory, respecting `SMITH_NO_CACHE=1` and
/// `SMITH_CACHE_DIR`.
pub(crate) fn cache_dir() -> Option<PathBuf> {
    if let Some(dir) = OVERRIDE_DIR.with(|slot| slot.borrow().clone()) {
        return Some(dir);
    }
    if is_disabled() {
        return None;
    }
    if let Some(dir) = std::env::var_os("SMITH_CACHE_DIR")
        && !dir.is_empty()
    {
        return Some(PathBuf::from(dir));
    }
    #[cfg(windows)]
    {
        std::env::var_os("LOCALAPPDATA")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join("smith").join("cache"))
    }
    #[cfg(not(windows))]
    {
        if let Some(xdg) = std::env::var_os("XDG_CACHE_HOME")
            && !xdg.is_empty()
        {
            return Some(PathBuf::from(xdg).join("smith"));
        }
        std::env::var_os("HOME")
            .filter(|v| !v.is_empty())
            .map(|v| PathBuf::from(v).join(".cache").join("smith"))
    }
}

/// Maximum on-disk cache size in bytes, respecting `SMITH_CACHE_MAX_MB`.
pub(crate) fn max_bytes() -> u64 {
    let mb = std::env::var("SMITH_CACHE_MAX_MB")
        .ok()
        .and_then(|s| s.trim().parse::<u64>().ok())
        .unwrap_or(DEFAULT_MAX_MB);
    mb.saturating_mul(1024 * 1024)
}

fn entry_path(dir: &Path, kind: char, key: &[u8; 32]) -> PathBuf {
    dir.join(format!(
        "{kind}-{}-{}.scache",
        build_id_short(),
        sha256::hex(key)
    ))
}

/// Reads and verifies an integrity-checked cache entry.
fn read_raw(kind: char, key: &[u8; 32]) -> Option<Vec<u8>> {
    let dir = cache_dir()?;
    let path = entry_path(&dir, kind, key);
    let data = fs::read(&path).ok()?;
    // Envelope: 8-byte magic + 4-byte payload length + 32-byte payload SHA-256 + payload.
    const HEADER: usize = 8 + 4 + 32;
    if data.len() < HEADER || &data[..8] != MAGIC {
        return None;
    }
    let len = u32::from_le_bytes(data[8..12].try_into().ok()?) as usize;
    if data.len() != HEADER + len {
        return None;
    }
    let expected_hash = &data[12..44];
    let payload = &data[HEADER..];
    if sha256::digest(payload) != expected_hash {
        return None;
    }
    // Opportunistically refresh `mtime` on hits only when older than threshold.
    if let Ok(meta) = fs::metadata(&path)
        && let Ok(modified) = meta.modified()
        && let Ok(age) = SystemTime::now().duration_since(modified)
        && age >= TOUCH_THRESHOLD
        && let Ok(file) = OpenOptions::new().write(true).open(&path)
    {
        let _ = file.set_modified(SystemTime::now());
    }
    Some(payload.to_vec())
}

/// Writes an integrity-checked cache entry via temp-file + atomic rename.
/// Returns `true` if the entry was written (so the caller can trigger a trim).
fn write_raw(kind: char, key: &[u8; 32], payload: &[u8]) -> bool {
    let Some(dir) = cache_dir() else {
        return false;
    };
    let cap = max_bytes();
    if cap == 0 {
        return false;
    }
    let Ok(len_u32) = u32::try_from(payload.len()) else {
        return false;
    };
    if fs::create_dir_all(&dir).is_err() {
        return false;
    }
    let dest = entry_path(&dir, kind, key);
    let seq = TMP_COUNTER.fetch_add(1, Ordering::Relaxed);
    let pid = std::process::id();
    let key_hex = sha256::hex(key);
    let tmp = dir.join(format!(".tmp-{pid}-{seq}-{}", &key_hex[..12]));
    let hash = sha256::digest(payload);

    let write_ok = (|| -> std::io::Result<()> {
        let mut file = OpenOptions::new().write(true).create_new(true).open(&tmp)?;
        file.write_all(MAGIC)?;
        file.write_all(&len_u32.to_le_bytes())?;
        file.write_all(&hash)?;
        file.write_all(payload)?;
        Ok(())
    })();
    if write_ok.is_err() {
        let _ = fs::remove_file(&tmp);
        return false;
    }
    if fs::rename(&tmp, &dest).is_err() {
        // Ignore ENOENT / concurrent rename races; clean up temp file if still present.
        let _ = fs::remove_file(&tmp);
        return false;
    }
    WRITTEN_SINCE_TRIM.fetch_add(payload.len() as u64 + 44, Ordering::Relaxed);
    true
}

/// Enforces the bounded cache size cap (`SMITH_CACHE_MAX_MB`), evicting entries
/// from older compiler builds first and then oldest-used entries by `mtime`
/// down to ~75% of the cap. Safe to call concurrently from parallel processes.
pub(crate) fn trim_if_needed() {
    let Some(dir) = cache_dir() else {
        return;
    };
    let cap = max_bytes();
    let threshold = (cap / 8).max(64 * 1024);
    let is_first = !FIRST_TRIM.swap(true, Ordering::Relaxed);
    if !is_first && WRITTEN_SINCE_TRIM.load(Ordering::Relaxed) < threshold {
        return;
    }
    WRITTEN_SINCE_TRIM.store(0, Ordering::Relaxed);
    let Ok(entries) = fs::read_dir(&dir) else {
        return;
    };
    let current_tag = format!("-{}-", build_id_short());
    let now = SystemTime::now();

    struct Item {
        path: PathBuf,
        name: String,
        size: u64,
        mtime: SystemTime,
        current_build: bool,
    }

    let mut items = Vec::new();
    let mut total: u64 = 0;

    for entry in entries.flatten() {
        let path = entry.path();
        let Some(name) = path.file_name().and_then(|n| n.to_str()) else {
            continue;
        };
        let Ok(meta) = entry.metadata() else {
            continue;
        };
        if !meta.is_file() {
            continue;
        }
        if name.starts_with(".tmp-") {
            if let Ok(modified) = meta.modified()
                && let Ok(age) = now.duration_since(modified)
                && age >= STALE_TMP_AGE
            {
                let _ = fs::remove_file(&path);
            }
            continue;
        }
        if !name.ends_with(".scache") {
            continue;
        }
        let size = meta.len();
        let mtime = meta.modified().unwrap_or(SystemTime::UNIX_EPOCH);
        let current_build = name.contains(&current_tag);
        let name = name.to_string();
        total = total.saturating_add(size);
        items.push(Item {
            path,
            name,
            size,
            mtime,
            current_build,
        });
    }

    if total <= cap {
        return;
    }

    let target = (cap / 4).saturating_mul(3);
    // Evict stale compiler-version entries first, then oldest-used by mtime.
    items.sort_by(|a, b| {
        a.current_build
            .cmp(&b.current_build)
            .then_with(|| a.mtime.cmp(&b.mtime))
            .then_with(|| a.name.cmp(&b.name))
    });

    for item in items {
        if total <= target {
            break;
        }
        // Ignore ENOENT if another concurrent process evicted this entry first.
        match fs::remove_file(&item.path) {
            Ok(()) => {
                total = total.saturating_sub(item.size);
            }
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
                total = total.saturating_sub(item.size);
            }
            Err(_) => {}
        }
    }
}

/// Loads a cached `Checked` entry (valid program) for an entry-level Merkle key.
pub(crate) fn load_checked(key: &[u8; 32]) -> Option<Checked> {
    let raw = read_raw('c', key);
    if let Some(bytes) = raw
        && let Some(checked) = scalar_codec::decode_checked(&bytes)
    {
        ENTRY_HITS.set(ENTRY_HITS.get() + 1);
        return Some(checked);
    }
    ENTRY_MISSES.set(ENTRY_MISSES.get() + 1);
    None
}

/// Stores a `Checked` entry for an entry-level Merkle key.
pub(crate) fn store_checked(key: &[u8; 32], checked: &Checked) {
    let payload = scalar_codec::encode_checked(checked);
    if write_raw('c', key, &payload) {
        trim_if_needed();
    }
}

/// Loads cached diagnostics (`Err(Vec<Error>)`) for an entry-level Merkle key.
pub(crate) fn load_errors(key: &[u8; 32]) -> Option<Vec<Error>> {
    let bytes = read_raw('e', key)?;
    let errors = scalar_codec::decode_errors(&bytes)?;
    ENTRY_HITS.set(ENTRY_HITS.get() + 1);
    Some(errors)
}

/// Stores diagnostics (`Err(Vec<Error>)`) for an entry-level Merkle key.
pub(crate) fn store_errors(key: &[u8; 32], errors: &[Error]) {
    let payload = scalar_codec::encode_errors(errors);
    if write_raw('e', key, &payload) {
        trim_if_needed();
    }
}

/// Loads a cached user `.smith` module, shifting its `Pos` line numbers into
/// `line_add` (`slot * STEP`).
pub(crate) fn load_user_module(key: &[u8; 32], line_add: usize) -> Option<CachedUserModule> {
    if let Some(bytes) = read_raw('m', key)
        && let Some(module) = ast_codec::decode_user_module(&bytes, line_add)
    {
        USER_MODULE_HITS.set(USER_MODULE_HITS.get() + 1);
        return Some(module);
    }
    USER_MODULE_MISSES.set(USER_MODULE_MISSES.get() + 1);
    None
}

/// Stores a pre-encoded normalized user `.smith` module along with the
/// unshifted `(start, end)` spans of functions/`impl`s already verified with
/// zero errors.
pub(crate) fn store_user_module(
    key: &[u8; 32],
    encoded_file: &[u8],
    verified_spans: &[(Pos, Pos)],
) -> bool {
    let payload = ast_codec::encode_user_module_from_encoded(encoded_file, verified_spans);
    write_raw('m', key, &payload)
}

/// Loads a cached built-in `std/` module outline and parsed pieces.
pub(crate) fn load_std_disk(key: &[u8; 32]) -> Option<CachedStdDisk> {
    if let Some(bytes) = read_raw('s', key)
        && let Some(data) = ast_codec::decode_std_disk(&bytes)
    {
        STD_MODULE_HITS.set(STD_MODULE_HITS.get() + 1);
        return Some(data);
    }
    STD_MODULE_MISSES.set(STD_MODULE_MISSES.get() + 1);
    None
}

/// Reads an existing `std/` disk entry without updating hit/miss telemetry,
/// used to merge newly parsed pieces across concurrent `smith` processes.
pub(crate) fn read_std_disk_silent(key: &[u8; 32]) -> Option<CachedStdDisk> {
    let bytes = read_raw('s', key)?;
    ast_codec::decode_std_disk(&bytes)
}

/// Stores a built-in `std/` module outline and parsed pieces.
pub(crate) fn store_std_disk(key: &[u8; 32], data: &CachedStdDisk) -> bool {
    let payload = ast_codec::encode_std_disk(data);
    write_raw('s', key, &payload)
}

/// Loads cached parsed `std/prelude.smith` items.
pub(crate) fn load_prelude_disk(key: &[u8; 32]) -> Option<CachedPreludeDisk> {
    if let Some(bytes) = read_raw('p', key)
        && let Some(data) = ast_codec::decode_prelude_disk(&bytes)
    {
        PRELUDE_HITS.set(PRELUDE_HITS.get() + 1);
        return Some(data);
    }
    PRELUDE_MISSES.set(PRELUDE_MISSES.get() + 1);
    None
}

/// Reads an existing `prelude` disk entry without updating hit/miss telemetry,
/// used to merge newly parsed items across concurrent `smith` processes.
pub(crate) fn read_prelude_disk_silent(key: &[u8; 32]) -> Option<CachedPreludeDisk> {
    let bytes = read_raw('p', key)?;
    ast_codec::decode_prelude_disk(&bytes)
}

/// Stores parsed `std/prelude.smith` items.
pub(crate) fn store_prelude_disk(key: &[u8; 32], data: &CachedPreludeDisk) -> bool {
    let payload = ast_codec::encode_prelude_disk(data);
    write_raw('p', key, &payload)
}
