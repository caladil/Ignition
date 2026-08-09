//! Logging subsystem — see `docs/SPEC-02-Logging.md`.
//!
//! Structured, level-filtered logging built on `tracing` + `tracing-subscriber`:
//! near zero-cost when disabled, written to files when enabled. Consumers switch
//! it on from their own config by embedding [`LogConfig`] in their schema.
//!
//! The writer is Ignition's own: a synchronous, byte-counting file writer that
//! replaced `tracing-appender` in v0.3.0 (ticket `58d66c`), which is also what
//! makes size-based rolling (`77096b`) and roll-time retention possible. The
//! level filter is installed through `tracing_subscriber::reload`, so
//! `logging.level` can be swapped on a live process (`c38eec`).
//!
//! The same rule as config applies: **logging never crashes a surface.** If the
//! log directory or file cannot be created, `init` logs one warning to stderr
//! and installs a no-op guard; the host application keeps running. The same is
//! true mid-flight: a failed roll degrades to dropping records, never a panic.

use std::fs::{File, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Deserializer, Serialize};
use tracing::level_filters::LevelFilter;
use tracing_subscriber::fmt::MakeWriter;
use tracing_subscriber::layer::SubscriberExt;
use tracing_subscriber::registry::Registry;
use tracing_subscriber::reload;

/// When a new log file is started (SPEC-02 §4, ticket `77096b`).
///
/// `Run` is the historical contract and stays the default, so short-lived
/// consumers (CLIs, desktop apps) are bit-for-bit unchanged. `Size` exists for
/// daemons, where a per-launch policy never fires.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize)]
#[serde(rename_all = "lowercase")]
pub enum Rotation {
    /// One file per process launch. The default.
    #[default]
    Run,
    /// Roll to a new file once the current one reaches
    /// [`LogConfig::max_bytes`], pruning to `keep` at each roll.
    Size,
}

impl Rotation {
    /// Parse a config string case-insensitively. Anything unrecognized falls
    /// back to [`Rotation::Run`] rather than failing the whole config load —
    /// the same leniency `level` has had since 2026-07-23 (SPEC-02 §2).
    fn parse(raw: &str) -> Self {
        match raw.trim().to_ascii_lowercase().as_str() {
            "size" => Self::Size,
            _ => Self::Run,
        }
    }
}

fn deserialize_rotation<'de, D>(deserializer: D) -> Result<Rotation, D::Error>
where
    D: Deserializer<'de>,
{
    let raw = String::deserialize(deserializer)?;
    Ok(Rotation::parse(&raw))
}

/// Shared config sub-schema consumers embed in their own config (SPEC-01 §2),
/// so logging is controlled from the same file as everything else.
///
/// ```toml
/// [logging]
/// enabled   = true
/// # dir     = "C:/custom/logs"   # optional; defaults to logs/ next to config
/// keep      = 5
/// level     = "info"
/// rotation  = "run"              # "run" (default) | "size"
/// max_bytes = 4194304            # 4 MiB; only consulted when rotation = "size"
/// ```
#[derive(Debug, Clone, Serialize, Deserialize, PartialEq, Eq)]
pub struct LogConfig {
    /// Master on/off switch. Default: `true` (maintainer ruling, 2026-07-23).
    #[serde(default = "default_enabled")]
    pub enabled: bool,
    /// Log directory. Default: a `logs/` folder next to the config file.
    #[serde(default)]
    pub dir: Option<PathBuf>,
    /// Number of *previous* log files retained, in addition to the current one.
    /// Default: 5 (so up to 6 files may exist on disk).
    #[serde(default = "default_keep")]
    pub keep: usize,
    /// Max level: `"error" | "warn" | "info" | "debug" | "trace"`.
    /// Default: `"info"`.
    #[serde(default = "default_level")]
    pub level: Option<String>,
    /// When a new file is started: `"run"` (default) or `"size"`
    /// (ticket `77096b`).
    #[serde(default, deserialize_with = "deserialize_rotation")]
    pub rotation: Rotation,
    /// Roll threshold in bytes, consulted only under [`Rotation::Size`].
    /// Default: 4 MiB.
    #[serde(default = "default_max_bytes")]
    pub max_bytes: u64,
}

fn default_enabled() -> bool {
    true
}
fn default_keep() -> usize {
    5
}
fn default_level() -> Option<String> {
    Some("info".to_string())
}
/// 4 MiB — roughly a week for a typical daemon at `info`, with ~4x headroom
/// (ticket `77096b`, "Default `max_bytes` — derivation").
fn default_max_bytes() -> u64 {
    4 * 1024 * 1024
}

impl Default for LogConfig {
    fn default() -> Self {
        Self {
            enabled: default_enabled(),
            dir: None,
            keep: default_keep(),
            level: default_level(),
            rotation: Rotation::default(),
            max_bytes: default_max_bytes(),
        }
    }
}

/// Errors [`init`] can surface. Consumers may treat these as non-fatal — the
/// app still runs, just without file logging.
#[derive(Debug, thiserror::Error)]
pub enum LogError {
    /// A `tracing` subscriber was already installed (double-init).
    #[error("a tracing subscriber was already installed")]
    Init,
}

/// A live handle on the installed level filter (ticket `c38eec`).
///
/// Obtained from [`LogGuard::level_handle`]. Changing the level takes effect
/// immediately on the running process — the writer and the current log file are
/// untouched. A handle from a disabled or degraded `init` is inert.
///
/// The subscriber type behind this is deliberately not in the signature:
/// foundations stay hidden behind Ignition's API (ADR-001 §4).
#[derive(Clone)]
pub struct LevelHandle {
    inner: Option<reload::Handle<LevelFilter, Registry>>,
}

impl LevelHandle {
    /// An inert handle — no subscriber to talk to.
    fn inert() -> Self {
        Self { inner: None }
    }

    /// Whether this handle is attached to a live subscriber.
    #[must_use]
    pub fn is_active(&self) -> bool {
        self.inner.is_some()
    }

    /// Swap the max level on the live subscriber, using the same five-level
    /// vocabulary and the same `info` fallback as [`init`] (SPEC-02 §2/§3).
    ///
    /// Returns `false` if the handle is inert (logging disabled or degraded) or
    /// the subscriber is gone.
    pub fn set_level(&self, level: Option<&str>) -> bool {
        match &self.inner {
            Some(handle) => handle.reload(build_level_filter(level)).is_ok(),
            None => false,
        }
    }

    /// The level currently in force, as one of the five documented names.
    /// `None` if the handle is inert.
    #[must_use]
    pub fn level(&self) -> Option<&'static str> {
        let current = self.inner.as_ref()?.clone_current()?;
        Some(level_name(current))
    }
}

impl std::fmt::Debug for LevelHandle {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LevelHandle")
            .field("active", &self.is_active())
            .field("level", &self.level())
            .finish()
    }
}

/// Holds the logging machinery alive for the process lifetime. Dropping it
/// flushes and closes the log file and stops logging. A guard from a disabled
/// or degraded `init` owns nothing.
#[must_use = "dropping the LogGuard immediately flushes and stops file logging"]
pub struct LogGuard {
    writer: Option<LogWriter>,
    level: LevelHandle,
}

impl LogGuard {
    /// A guard that owns nothing — disabled or degraded logging.
    fn inert() -> Self {
        Self {
            writer: None,
            level: LevelHandle::inert(),
        }
    }

    /// A handle for changing the log level on the running process
    /// (ticket `c38eec`). Cheap to clone and hand to whatever owns the trigger.
    #[must_use]
    pub fn level_handle(&self) -> LevelHandle {
        self.level.clone()
    }
}

impl Drop for LogGuard {
    fn drop(&mut self) {
        if let Some(writer) = &self.writer {
            writer.close();
        }
    }
}

impl std::fmt::Debug for LogGuard {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("LogGuard")
            .field("active", &self.writer.is_some())
            .finish()
    }
}

/// Initialize logging for `app_name` from `cfg`. Call once at startup and hold
/// the returned guard for the process lifetime.
///
/// * **Disabled** (`enabled = false`) → no subscriber is installed, no file or
///   directory is touched, and the returned guard owns nothing.
/// * **Enabled** → resolve the log dir (`cfg.dir`, else `logs/` next to the
///   config path), ensure it exists, run retention (SPEC-02 §4), open a new
///   timestamped log file, and install a `tracing-subscriber` writing to it at
///   `cfg.level` through a reloadable filter.
///
/// Degrades rather than aborting: if the directory or file cannot be created, a
/// single warning is written to stderr and a no-op guard is returned. The only
/// hard error is [`LogError::Init`] (a subscriber was already installed).
pub fn init(app_name: &str, cfg: &LogConfig) -> Result<LogGuard, LogError> {
    if !cfg.enabled {
        return Ok(LogGuard::inert());
    }

    let dir = resolve_log_dir(app_name, cfg);
    if let Err(source) = std::fs::create_dir_all(&dir) {
        // Degrade — never crash a surface (SPEC-02 §3). stderr is the one
        // channel guaranteed to exist when file logging has just failed. There
        // is deliberately no error variant for this: `LogError::Dir` was
        // documented but never constructible, and was removed in the v0.3.0
        // break rather than left advertising a failure mode we cannot produce
        // (ticket `607cfa`, ruled A).
        eprintln!(
            "ignition: could not create log directory {}: {source}; file logging disabled",
            dir.display()
        );
        return Ok(LogGuard::inert());
    }

    // Retention runs before the new file is opened, so at most `keep` previous
    // files remain and after opening there are at most `keep + 1` (SPEC-02 §4).
    // Under `rotation = "size"` the writer repeats this at every roll.
    run_retention(&dir, app_name, cfg.keep);

    let mut files = LogFiles::new(dir, app_name.to_string());
    let file = match files.open_next() {
        Ok(f) => f,
        Err(source) => {
            eprintln!(
                "ignition: could not create a log file in {}: {source}; file logging disabled",
                files.dir.display()
            );
            return Ok(LogGuard::inert());
        }
    };

    let writer = LogWriter::new(WriterState {
        files,
        file: Some(file),
        bytes: 0,
        rotation: cfg.rotation,
        max_bytes: cfg.max_bytes,
        keep: cfg.keep,
    });

    // The filter goes in behind a reload layer whether or not anyone ever swaps
    // it: installing it later would mean rebuilding the subscriber (`c38eec`).
    let (filter, handle) =
        reload::Layer::<LevelFilter, Registry>::new(build_level_filter(cfg.level.as_deref()));

    let subscriber = Registry::default().with(filter).with(
        tracing_subscriber::fmt::layer()
            .with_ansi(false)
            .with_writer(writer.clone()),
    );

    match tracing::subscriber::set_global_default(subscriber) {
        Ok(()) => Ok(LogGuard {
            writer: Some(writer),
            level: LevelHandle {
                inner: Some(handle),
            },
        }),
        // A subscriber already exists — surface it as a double-init error, and
        // close the file we just opened so we do not leak a handle.
        Err(_) => {
            writer.close();
            Err(LogError::Init)
        }
    }
}

/// Build the max-level filter from the configured level string. Only the five
/// documented levels are honored (case-insensitively); anything else falls back
/// to `info` rather than being reinterpreted as a `tracing` *target* directive
/// (which is what the since-removed `EnvFilter` would have done with an
/// arbitrary word). See SPEC-02 §2/§3 and ticket `58d66c`.
fn build_level_filter(level: Option<&str>) -> LevelFilter {
    match level.unwrap_or("info").to_ascii_lowercase().as_str() {
        "error" => LevelFilter::ERROR,
        "warn" => LevelFilter::WARN,
        "debug" => LevelFilter::DEBUG,
        "trace" => LevelFilter::TRACE,
        _ => LevelFilter::INFO,
    }
}

/// The config spelling of a level filter — the inverse of [`build_level_filter`]
/// over the five documented levels.
fn level_name(filter: LevelFilter) -> &'static str {
    match filter {
        LevelFilter::ERROR => "error",
        LevelFilter::WARN => "warn",
        LevelFilter::DEBUG => "debug",
        LevelFilter::TRACE => "trace",
        LevelFilter::OFF => "off",
        _ => "info",
    }
}

/// Resolve the effective log directory: an explicit `cfg.dir` (with `~`
/// expanded), else `logs/` next to the config file (SPEC-01 §4).
fn resolve_log_dir(app_name: &str, cfg: &LogConfig) -> PathBuf {
    if let Some(dir) = &cfg.dir {
        return crate::config::expand_tilde(dir);
    }
    match crate::config::config_path(app_name) {
        Some(cfg_path) => cfg_path
            .parent()
            .map(|p| p.join("logs"))
            .unwrap_or_else(|| PathBuf::from("logs")),
        None => PathBuf::from("logs"),
    }
}

// ---------------------------------------------------------------------------
// The writer (ticket `58d66c` cut 3, ticket `77096b`)
// ---------------------------------------------------------------------------

/// Names and opens this app's log files, in order.
///
/// A same-second collision is possible under `rotation = "size"` (and between
/// two instances of the same app), so a colliding name gets an `_NNN`
/// discriminator. `_` is chosen deliberately: it sorts after `.` and after every
/// digit, so `<app>-<ts>.log` < `<app>-<ts>_001.log` < `<app>-<ts+1s>.log` and
/// [`run_retention`]'s lexicographic prune stays chronological (`77096b`).
///
/// The sequence is remembered rather than probed, because retention can *free*
/// an earlier name mid-second — reusing it would put a newer file ahead of an
/// older one in the sort, and mis-prune from then on.
struct LogFiles {
    dir: PathBuf,
    app_name: String,
    /// Timestamp the current sequence belongs to; `seq` resets when it changes.
    last_ts: String,
    seq: u32,
}

impl LogFiles {
    fn new(dir: PathBuf, app_name: String) -> Self {
        Self {
            dir,
            app_name,
            last_ts: String::new(),
            seq: 0,
        }
    }

    fn name(&self, ts: &str, seq: u32) -> PathBuf {
        let app = &self.app_name;
        if seq == 0 {
            self.dir.join(format!("{app}-{ts}.log"))
        } else {
            self.dir.join(format!("{app}-{ts}_{seq:03}.log"))
        }
    }

    /// Open the next log file, never truncating an existing one.
    fn open_next(&mut self) -> std::io::Result<File> {
        let ts = timestamp();
        if ts == self.last_ts {
            self.seq = self.seq.saturating_add(1);
        } else {
            self.last_ts = ts;
            self.seq = 0;
        }

        let ts = self.last_ts.clone();
        let mut candidate = self.name(&ts, self.seq);
        while self.seq < 1_000 {
            match OpenOptions::new()
                .append(true)
                .create_new(true)
                .open(&candidate)
            {
                Ok(file) => return Ok(file),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {
                    self.seq = self.seq.saturating_add(1);
                    candidate = self.name(&ts, self.seq);
                }
                Err(e) => return Err(e),
            }
        }
        // A thousand files inside one second: append to the last candidate
        // rather than give up on logging entirely.
        OpenOptions::new()
            .append(true)
            .create(true)
            .open(&candidate)
    }
}

/// Everything the writer needs to keep writing — and to start a new file.
struct WriterState {
    files: LogFiles,
    /// `None` once logging has degraded (failed roll) or the guard was dropped;
    /// records are then discarded rather than crashing the surface.
    file: Option<File>,
    /// Bytes written to the *current* file. Tracked here rather than by
    /// `stat`-ing per record (ticket `77096b`).
    bytes: u64,
    rotation: Rotation,
    max_bytes: u64,
    keep: usize,
}

impl WriterState {
    /// Write one formatted record, then roll if it pushed the file over the
    /// threshold. `tracing-subscriber`'s `fmt` layer emits a whole event in a
    /// single write, so rolling afterwards never splits a line.
    fn write_record(&mut self, buf: &[u8]) {
        let Some(file) = self.file.as_mut() else {
            return;
        };
        if file.write_all(buf).is_err() {
            return;
        }
        self.bytes = self.bytes.saturating_add(buf.len() as u64);
        if self.rotation == Rotation::Size && self.bytes >= self.max_bytes {
            self.roll();
        }
    }

    /// Close the current file, prune, and open the next one.
    ///
    /// Ordering matters twice over: the current file is closed *before*
    /// `run_retention` because Windows refuses to delete an open file, and
    /// pruning happens *before* the new file exists so `keep` counts previous
    /// files only — exactly as at `init` (SPEC-02 §4).
    fn roll(&mut self) {
        if let Some(mut file) = self.file.take() {
            let _ = file.flush();
        }
        run_retention(&self.files.dir, &self.files.app_name, self.keep);
        self.bytes = 0;
        match self.files.open_next() {
            Ok(file) => self.file = Some(file),
            Err(source) => {
                eprintln!(
                    "ignition: could not roll to a new log file in {}: {source}; file logging stopped",
                    self.files.dir.display()
                );
            }
        }
    }
}

/// The `MakeWriter` handed to `tracing-subscriber`. Cloning shares the file and
/// the byte counter; the `fmt` layer clones one per event.
#[derive(Clone)]
struct LogWriter(Arc<Mutex<WriterState>>);

impl LogWriter {
    fn new(state: WriterState) -> Self {
        Self(Arc::new(Mutex::new(state)))
    }

    /// Lock the state, recovering from a poisoned mutex rather than panicking —
    /// a panic in some other thread's logging must not take down this one.
    fn lock(&self) -> MutexGuard<'_, WriterState> {
        self.0
            .lock()
            .unwrap_or_else(|poisoned| poisoned.into_inner())
    }

    /// Flush and close the current file. Subsequent records are discarded.
    fn close(&self) {
        let mut state = self.lock();
        if let Some(mut file) = state.file.take() {
            let _ = file.flush();
        }
    }
}

impl Write for LogWriter {
    fn write(&mut self, buf: &[u8]) -> std::io::Result<usize> {
        self.lock().write_record(buf);
        // Always report success: a failed log write degrades silently instead of
        // surfacing an error into the caller's instrumentation (SPEC-02 §3).
        Ok(buf.len())
    }

    fn flush(&mut self) -> std::io::Result<()> {
        if let Some(file) = self.lock().file.as_mut() {
            let _ = file.flush();
        }
        Ok(())
    }
}

impl<'a> MakeWriter<'a> for LogWriter {
    type Writer = LogWriter;

    fn make_writer(&'a self) -> Self::Writer {
        self.clone()
    }
}

/// Delete the oldest `<app_name>-*.log` files until at most `keep` remain.
/// Called before every new file is opened — at `init`, and at every size roll
/// (ticket `77096b`). Best-effort: unreadable directories or undeletable files
/// are ignored so retention can never crash a surface.
fn run_retention(dir: &Path, app_name: &str, keep: usize) {
    let prefix = format!("{app_name}-");
    let read = match std::fs::read_dir(dir) {
        Ok(rd) => rd,
        Err(_) => return,
    };
    let mut logs: Vec<PathBuf> = read
        .filter_map(|entry| entry.ok().map(|e| e.path()))
        .filter(|p| {
            let is_log = p.extension().and_then(|e| e.to_str()) == Some("log");
            let named = p
                .file_name()
                .and_then(|n| n.to_str())
                .is_some_and(|n| n.starts_with(&prefix));
            is_log && named
        })
        .collect();

    // Timestamp filenames (`YYYYMMDD-HHMMSS`) sort chronologically as strings.
    logs.sort();
    if logs.len() > keep {
        for old in &logs[..logs.len() - keep] {
            let _ = std::fs::remove_file(old);
        }
    }
}

// ---------------------------------------------------------------------------
// Timestamp (ticket `58d66c` cut 4 — replaces the `time` crate)
// ---------------------------------------------------------------------------

/// UTC timestamp for a log filename: `YYYYMMDD-HHMMSS`.
fn timestamp() -> String {
    let secs = SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| d.as_secs());
    format_timestamp(secs)
}

/// Render Unix seconds as `YYYYMMDD-HHMMSS` in UTC.
///
/// The shape is load-bearing: [`run_retention`] sorts filenames as strings and
/// relies on it being fixed-width and chronologically ordered.
fn format_timestamp(secs: u64) -> String {
    let days = (secs / 86_400) as i64;
    let rem = secs % 86_400;
    let (year, month, day) = civil_from_days(days);
    let (hh, mm, ss) = (rem / 3_600, (rem % 3_600) / 60, rem % 60);
    format!("{year:04}{month:02}{day:02}-{hh:02}{mm:02}{ss:02}")
}

/// Days since the Unix epoch → proleptic-Gregorian `(year, month, day)`.
///
/// Howard Hinnant's `civil_from_days`, the standard branch-free algorithm, using
/// an era of 400 years shifted to start at 0000-03-01. Replaces the `time` crate
/// for Ignition's single timestamp (ticket `58d66c`).
fn civil_from_days(days: i64) -> (i64, u32, u32) {
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097); // [0, 146096]
    let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365; // [0, 399]
    let y = yoe + era * 400;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100); // [0, 365]
    let mp = (5 * doy + 2) / 153; // [0, 11], March = 0
    let d = doy - (153 * mp + 2) / 5 + 1; // [1, 31]
    let m = if mp < 10 { mp + 3 } else { mp - 9 }; // [1, 12]
    (if m <= 2 { y + 1 } else { y }, m as u32, d as u32)
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn defaults_match_spec() {
        let d = LogConfig::default();
        assert!(d.enabled, "enabled defaults to true (maintainer ruling)");
        assert_eq!(d.dir, None);
        assert_eq!(d.keep, 5);
        assert_eq!(d.level.as_deref(), Some("info"));
        assert_eq!(d.rotation, Rotation::Run, "run rotation stays the default");
        assert_eq!(d.max_bytes, 4 * 1024 * 1024);
    }

    #[test]
    fn partial_toml_keeps_other_defaults() {
        // Deserializing a table that sets only `enabled` must keep the rest at
        // their spec defaults (field-level serde defaults).
        let cfg: LogConfig = toml::from_str("enabled = false\n").unwrap();
        assert!(!cfg.enabled);
        assert_eq!(cfg.keep, 5);
        assert_eq!(cfg.level.as_deref(), Some("info"));
        assert_eq!(cfg.rotation, Rotation::Run);
        assert_eq!(cfg.max_bytes, 4 * 1024 * 1024);
    }

    #[test]
    fn rotation_round_trips_and_degrades_on_typos() {
        let cfg: LogConfig = toml::from_str("rotation = \"size\"\nmax_bytes = 1024\n").unwrap();
        assert_eq!(cfg.rotation, Rotation::Size);
        assert_eq!(cfg.max_bytes, 1024);

        // Case-insensitive, like `level`.
        let cfg: LogConfig = toml::from_str("rotation = \"SIZE\"\n").unwrap();
        assert_eq!(cfg.rotation, Rotation::Size);

        // A typo falls back to the default policy instead of failing the whole
        // config load (SPEC-02 §2).
        let cfg: LogConfig = toml::from_str("rotation = \"hourly\"\n").unwrap();
        assert_eq!(cfg.rotation, Rotation::Run);

        // And it serializes back as the lowercase config spelling.
        let toml = toml::to_string(&LogConfig {
            rotation: Rotation::Size,
            ..Default::default()
        })
        .unwrap();
        assert!(toml.contains("rotation = \"size\""), "{toml}");
    }

    #[test]
    fn disabled_init_touches_no_files() {
        let dir = tempfile::tempdir().unwrap();
        let logdir = dir.path().join("logs");
        let cfg = LogConfig {
            enabled: false,
            dir: Some(logdir.clone()),
            keep: 5,
            level: Some("info".into()),
            ..Default::default()
        };
        let _guard = init("testapp", &cfg).expect("disabled init never errors");
        assert!(
            !logdir.exists(),
            "disabled path must not create the log dir"
        );
    }

    #[test]
    fn resolve_log_dir_honors_explicit_dir() {
        let cfg = LogConfig {
            dir: Some(PathBuf::from("/custom/logs")),
            ..Default::default()
        };
        assert_eq!(
            resolve_log_dir("testapp", &cfg),
            PathBuf::from("/custom/logs")
        );
    }

    #[test]
    fn resolve_log_dir_defaults_next_to_config() {
        let cfg = LogConfig::default();
        let dir = resolve_log_dir("testapp", &cfg);
        assert!(
            dir.ends_with("logs"),
            "default log dir is a logs/ folder: {dir:?}"
        );
    }

    // Create N fake log files with controlled, chronologically-ordered names.
    fn seed_logs(dir: &Path, app: &str, count: usize) -> Vec<PathBuf> {
        let mut made = Vec::new();
        for i in 0..count {
            // 20260101-000000, 000001, ... — sorts oldest-first.
            let name = format!("{app}-20260101-{:06}.log", i);
            let p = dir.join(name);
            std::fs::write(&p, b"x").unwrap();
            made.push(p);
        }
        made
    }

    // Every `<app>-*.log` in `dir`, oldest-first by name.
    fn log_files(dir: &Path, app: &str) -> Vec<PathBuf> {
        let prefix = format!("{app}-");
        let mut found: Vec<PathBuf> = std::fs::read_dir(dir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.extension().and_then(|e| e.to_str()) == Some("log")
                    && p.file_name()
                        .and_then(|n| n.to_str())
                        .is_some_and(|n| n.starts_with(&prefix))
            })
            .collect();
        found.sort();
        found
    }

    #[test]
    fn retention_keeps_at_most_keep_files() {
        let dir = tempfile::tempdir().unwrap();
        let made = seed_logs(dir.path(), "testapp", 8);
        run_retention(dir.path(), "testapp", 5);
        let remaining: Vec<_> = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .collect();
        assert_eq!(remaining.len(), 5, "keep=5 leaves 5 previous files");
        // The 3 oldest were removed; the 5 newest survive.
        for old in &made[..3] {
            assert!(!old.exists(), "oldest should be pruned: {old:?}");
        }
        for keep in &made[3..] {
            assert!(keep.exists(), "newest should remain: {keep:?}");
        }
    }

    #[test]
    fn retention_keep_zero_removes_all_previous() {
        let dir = tempfile::tempdir().unwrap();
        seed_logs(dir.path(), "testapp", 4);
        run_retention(dir.path(), "testapp", 0);
        let remaining = std::fs::read_dir(dir.path()).unwrap().count();
        assert_eq!(
            remaining, 0,
            "keep=0 keeps only the (not-yet-opened) current run"
        );
    }

    #[test]
    fn retention_at_exact_keep_deletes_nothing() {
        // Boundary: len == keep. Nothing should be pruned.
        let dir = tempfile::tempdir().unwrap();
        seed_logs(dir.path(), "testapp", 5);
        run_retention(dir.path(), "testapp", 5);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 5);
    }

    #[test]
    fn retention_below_keep_deletes_nothing() {
        // Boundary: len < keep. Nothing should be pruned.
        let dir = tempfile::tempdir().unwrap();
        seed_logs(dir.path(), "testapp", 2);
        run_retention(dir.path(), "testapp", 5);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 2);
    }

    #[test]
    fn retention_on_empty_dir_is_a_noop() {
        // Boundary: no files yet (first-ever run).
        let dir = tempfile::tempdir().unwrap();
        run_retention(dir.path(), "testapp", 5);
        assert_eq!(std::fs::read_dir(dir.path()).unwrap().count(), 0);
    }

    #[test]
    fn level_filter_honors_known_levels_and_falls_back() {
        assert_eq!(build_level_filter(Some("warn")), LevelFilter::WARN);
        // Case-insensitive.
        assert_eq!(build_level_filter(Some("ERROR")), LevelFilter::ERROR);
        assert_eq!(build_level_filter(Some("trace")), LevelFilter::TRACE);
        assert_eq!(build_level_filter(Some("debug")), LevelFilter::DEBUG);
        // Unrecognized level → info fallback, NOT a target directive.
        assert_eq!(build_level_filter(Some("verbose")), LevelFilter::INFO);
        assert_eq!(build_level_filter(Some("")), LevelFilter::INFO);
        // None (unset) → info.
        assert_eq!(build_level_filter(None), LevelFilter::INFO);
    }

    #[test]
    fn level_name_inverts_build_level_filter() {
        for name in ["error", "warn", "info", "debug", "trace"] {
            assert_eq!(level_name(build_level_filter(Some(name))), name);
        }
    }

    #[test]
    fn retention_ignores_foreign_files() {
        let dir = tempfile::tempdir().unwrap();
        seed_logs(dir.path(), "testapp", 6);
        std::fs::write(dir.path().join("otherapp-20260101-000000.log"), b"x").unwrap();
        std::fs::write(dir.path().join("notes.txt"), b"x").unwrap();
        run_retention(dir.path(), "testapp", 2);
        // Foreign files untouched; only testapp-*.log pruned to 2.
        assert!(dir.path().join("otherapp-20260101-000000.log").exists());
        assert!(dir.path().join("notes.txt").exists());
        let ours = std::fs::read_dir(dir.path())
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| {
                p.file_name()
                    .and_then(|n| n.to_str())
                    .is_some_and(|n| n.starts_with("testapp-"))
            })
            .count();
        assert_eq!(ours, 2);
    }

    #[test]
    fn timestamp_has_expected_shape() {
        let ts = timestamp();
        // YYYYMMDD-HHMMSS = 15 chars with a dash at index 8.
        assert_eq!(ts.len(), 15, "unexpected timestamp: {ts}");
        assert_eq!(&ts[8..9], "-");
        assert!(
            ts.chars()
                .enumerate()
                .all(|(i, c)| i == 8 || c.is_ascii_digit())
        );
    }

    #[test]
    fn timestamp_matches_known_utc_instants() {
        // Byte-identical to what `time`'s
        // `[year][month][day]-[hour][minute][second]` produced (ticket 58d66c);
        // `run_retention` sorts on this shape, so drift mis-prunes silently.
        assert_eq!(format_timestamp(0), "19700101-000000");
        assert_eq!(format_timestamp(86_399), "19700101-235959");
        assert_eq!(format_timestamp(86_400), "19700102-000000");
        assert_eq!(format_timestamp(946_684_799), "19991231-235959");
        assert_eq!(format_timestamp(946_684_800), "20000101-000000");
        // 2000 is a leap year (the century rule's exception).
        assert_eq!(format_timestamp(951_782_400), "20000229-000000");
        // 2100 is not.
        assert_eq!(format_timestamp(4_107_456_000), "21000228-000000");
        assert_eq!(format_timestamp(4_107_542_400), "21000301-000000");
        assert_eq!(format_timestamp(1_700_000_000), "20231114-221320");
        // 2024 leap day, both ends.
        assert_eq!(format_timestamp(1_709_164_800), "20240229-000000");
        assert_eq!(format_timestamp(1_709_251_199), "20240229-235959");
        assert_eq!(format_timestamp(1_709_251_200), "20240301-000000");
    }

    #[test]
    fn timestamps_are_monotone_and_fixed_width() {
        // The property `run_retention` actually depends on: later instants sort
        // after earlier ones as plain strings.
        let mut prev = format_timestamp(0);
        for secs in [1_u64, 60, 3_600, 86_400, 1_000_000_000, 1_700_000_000] {
            let next = format_timestamp(secs);
            assert_eq!(next.len(), 15);
            assert!(next > prev, "{next} should sort after {prev}");
            prev = next;
        }
    }

    #[test]
    fn open_next_never_truncates_a_same_second_collision() {
        let dir = tempfile::tempdir().unwrap();
        let mut naming = LogFiles::new(dir.path().to_path_buf(), "testapp".to_string());
        let mut first = naming.open_next().unwrap();
        first.write_all(b"first\n").unwrap();
        drop(first);

        drop(naming.open_next().unwrap());

        let files = log_files(dir.path(), "testapp");
        // Either the second landed in a later second (two distinct timestamps)
        // or it took an `_NNN` discriminator — either way, two files, and the
        // first one's contents survive.
        assert_eq!(files.len(), 2, "{files:?}");
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "first\n");
        // The disambiguated name must still sort last (chronological order).
        assert!(files[1] > files[0]);
    }

    #[test]
    fn open_next_does_not_reuse_a_pruned_name() {
        // Retention frees earlier names mid-second; reusing one would sort a
        // newer file ahead of an older one and mis-prune from then on (77096b).
        let dir = tempfile::tempdir().unwrap();
        let mut naming = LogFiles::new(dir.path().to_path_buf(), "testapp".to_string());
        let mut previous: Option<PathBuf> = None;
        for _ in 0..6 {
            drop(naming.open_next().unwrap());
            let current = log_files(dir.path(), "testapp")
                .pop()
                .expect("a file was opened");
            if let Some(prev) = &previous {
                assert!(current > *prev, "{current:?} must sort after {prev:?}");
            }
            // Free every earlier name, the way a keep=0 prune would.
            run_retention(dir.path(), "testapp", 0);
            previous = Some(current);
        }
    }

    // A writer wired to a temp dir, with no global subscriber involved.
    fn test_writer(dir: &Path, rotation: Rotation, max_bytes: u64, keep: usize) -> LogWriter {
        let mut files = LogFiles::new(dir.to_path_buf(), "testapp".to_string());
        let file = files.open_next().unwrap();
        LogWriter::new(WriterState {
            files,
            file: Some(file),
            bytes: 0,
            rotation,
            max_bytes,
            keep,
        })
    }

    #[test]
    fn size_rotation_rolls_at_the_byte_threshold() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = test_writer(dir.path(), Rotation::Size, 20, 5);

        // 10 bytes: under the threshold, still one file.
        writer.write_all(b"0123456789").unwrap();
        assert_eq!(log_files(dir.path(), "testapp").len(), 1);

        // 20 bytes: at the threshold, so the roll fires and a second file opens.
        writer.write_all(b"0123456789").unwrap();
        let files = log_files(dir.path(), "testapp");
        assert_eq!(files.len(), 2, "roll at max_bytes: {files:?}");
        assert_eq!(
            std::fs::read_to_string(&files[0]).unwrap(),
            "01234567890123456789",
            "the record that crossed the threshold is not split"
        );
        assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), "");

        // The counter reset with the new file.
        writer.write_all(b"abc").unwrap();
        let files = log_files(dir.path(), "testapp");
        assert_eq!(files.len(), 2, "no roll under the threshold: {files:?}");
        assert_eq!(std::fs::read_to_string(&files[1]).unwrap(), "abc");
    }

    #[test]
    fn size_rotation_prunes_to_keep_at_roll_time() {
        // The defect ticket 77096b names: retention used to fire only at init,
        // so a process that never restarts never pruned.
        let dir = tempfile::tempdir().unwrap();
        let mut writer = test_writer(dir.path(), Rotation::Size, 8, 2);

        for _ in 0..10 {
            writer.write_all(b"12345678").unwrap();
        }

        let files = log_files(dir.path(), "testapp");
        assert_eq!(
            files.len(),
            3,
            "keep=2 previous + the current file, without a restart: {files:?}"
        );
        // The current (last) file is the empty one just opened.
        assert_eq!(std::fs::read_to_string(&files[2]).unwrap(), "");
    }

    #[test]
    fn run_rotation_never_rolls() {
        // Regression guard: existing consumers are bit-for-bit unchanged.
        let dir = tempfile::tempdir().unwrap();
        let mut writer = test_writer(dir.path(), Rotation::Run, 8, 5);
        for _ in 0..50 {
            writer.write_all(b"12345678").unwrap();
        }
        let files = log_files(dir.path(), "testapp");
        assert_eq!(files.len(), 1, "run rotation writes one file: {files:?}");
        assert_eq!(std::fs::metadata(&files[0]).unwrap().len(), 400);
    }

    #[test]
    fn writer_degrades_to_a_noop_once_closed() {
        let dir = tempfile::tempdir().unwrap();
        let mut writer = test_writer(dir.path(), Rotation::Run, 1024, 5);
        writer.write_all(b"before").unwrap();
        writer.close();
        // Writing after close must not panic and must not resurrect the file.
        writer.write_all(b"after").unwrap();
        writer.flush().unwrap();
        let files = log_files(dir.path(), "testapp");
        assert_eq!(files.len(), 1);
        assert_eq!(std::fs::read_to_string(&files[0]).unwrap(), "before");
    }

    #[test]
    fn inert_level_handle_is_safe_to_use() {
        let handle = LevelHandle::inert();
        assert!(!handle.is_active());
        assert_eq!(handle.level(), None);
        assert!(
            !handle.set_level(Some("debug")),
            "an inert handle reports that it changed nothing"
        );
    }

    // Exactly one test drives the full enabled init + double-init, because
    // `set_global_default` installs a process-global subscriber that can only
    // succeed once per test binary.
    #[test]
    fn enabled_init_creates_file_then_double_init_errors() {
        let dir = tempfile::tempdir().unwrap();
        let logdir = dir.path().join("logs");
        let cfg = LogConfig {
            enabled: true,
            dir: Some(logdir.clone()),
            keep: 5,
            level: Some("debug".into()),
            ..Default::default()
        };
        let guard = init("testapp", &cfg).expect("enabled init");
        tracing::info!("hello from the test");

        // A timestamped log file exists.
        let files: Vec<_> = std::fs::read_dir(&logdir)
            .unwrap()
            .filter_map(|e| e.ok().map(|e| e.path()))
            .filter(|p| p.extension().and_then(|e| e.to_str()) == Some("log"))
            .collect();
        assert_eq!(files.len(), 1, "one log file opened for this run");

        // The reload seam is installed even though nothing has used it yet
        // (ticket c38eec) — and it reports the configured level.
        let handle = guard.level_handle();
        assert!(handle.is_active());
        assert_eq!(handle.level(), Some("debug"));
        assert!(
            handle.set_level(Some("warn")),
            "level swapped on a live subscriber"
        );
        assert_eq!(handle.level(), Some("warn"));
        assert_eq!(LevelFilter::current(), LevelFilter::WARN);
        assert!(handle.set_level(Some("trace")));
        assert_eq!(LevelFilter::current(), LevelFilter::TRACE);

        // Second init cannot install another global subscriber.
        let err = init("testapp", &cfg).unwrap_err();
        assert!(matches!(err, LogError::Init));

        drop(guard); // flushes
    }
}
