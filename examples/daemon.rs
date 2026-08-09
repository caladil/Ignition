//! Daemon-shaped consumer example (PLAN §3, Phase 6).
//!
//! `examples/smoke.rs` proved the v0.1 consumer contract for a short-lived,
//! CLI-shaped process. v0.3.0 adds a second shape — the long-lived daemon —
//! and this example is the end-to-end proof that its four rulings compose in
//! one process, in the order a real daemon would hit them:
//!
//! 1. **A locked value** (`edf5a4` D). The daemon defines its own schema with
//!    a `[daemon]` table that has two keys: `license_tier`, fixed by a
//!    compile-time TOML fragment ([`DAEMON_LOCKED`]), and `poll_seconds`, its
//!    sibling in the same table, which stays the user's to set. Locking is
//!    per-leaf, not per-table — proving that is the interesting part, not
//!    just that *a* key can be locked.
//! 2. **The ignored-override report** (`edf5a4` D). The temp config file
//!    tries to override the locked key anyway. `try_reloadable_reported()`
//!    hands back a [`LoadReport`](ignition::config::LoadReport) naming the
//!    ignored override — and it is warned about only *after*
//!    [`logging::init`], never before: config loads before logging exists, so
//!    Ignition returns the report instead of logging it itself (SPEC-01 §5.1).
//! 3. **Size-rotating logs** (`77096b` A). `rotation = "size"` with a
//!    `max_bytes` small enough that a modest burst of records rolls the file
//!    more than once, and retention holds the on-disk count to `keep + 1`.
//! 4. **A live level change** (`c38eec` A). The config file is rewritten with
//!    a different `logging.level`, [`Reloadable::reload`] re-layers it (the
//!    locked leaf survives the reload untouched), and the new level is wired
//!    through `level_handle().set_level(...)` — no re-`init`, no new file, no
//!    restart. An event that was filtered before the change is recorded after
//!    it.
//!
//! Everything runs against a throwaway temp directory, never a real user
//! config path (`smoke.rs`'s pattern). This is `tests/config_reload.rs`'s
//! shape, assembled and narrated end to end.
//!
//! Run with: `cargo run --example daemon`

use std::error::Error;
use std::path::{Path, PathBuf};

use ignition::config::{Loader, Reloadable};
use ignition::logging::{self, LogConfig, Rotation};
use serde::{Deserialize, Serialize};

/// Compile-time locked fragment: `daemon.license_tier` is fixed by the
/// application; `daemon.poll_seconds`, its sibling in the same table, is not
/// named here and stays the user's to set (per-leaf locking, `edf5a4` D).
const DAEMON_LOCKED: &str = include_str!("daemon.locked.toml");

fn default_poll_seconds() -> u64 {
    30
}

/// The daemon's own `[daemon]` table — Ignition never knows these keys. One
/// leaf (`license_tier`) is locked at compile time; its sibling
/// (`poll_seconds`) stays user-settable in the same table.
#[derive(Debug, Clone, Serialize, Deserialize)]
struct DaemonSection {
    #[serde(default = "default_poll_seconds")]
    poll_seconds: u64,
    #[serde(default)]
    license_tier: String,
}

impl Default for DaemonSection {
    fn default() -> Self {
        Self {
            poll_seconds: default_poll_seconds(),
            license_tier: String::new(),
        }
    }
}

/// The consumer's full schema: its own section plus Ignition's shared
/// `LogConfig` sub-schema, controlled from the same file.
#[derive(Debug, Default, Serialize, Deserialize)]
struct DaemonConfig {
    #[serde(default)]
    daemon: DaemonSection,
    #[serde(default)]
    logging: LogConfig,
}

/// Replace the config file in one step, so a reload can never observe it
/// half-written (mirrors `tests/config_reload.rs`).
fn rewrite(path: &Path, contents: &str) -> std::io::Result<()> {
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, contents)?;
    std::fs::rename(&tmp, path)
}

/// Every `.log` file currently in `dir`, oldest-first by name (the filename
/// contract, SPEC-02 §4.1, makes name order chronological).
fn log_files(dir: &Path) -> std::io::Result<Vec<PathBuf>> {
    let mut found: Vec<_> = std::fs::read_dir(dir)?
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("log"))
        .collect();
    found.sort();
    Ok(found)
}

/// Everything logged so far, across however many files have been rolled.
fn all_log_text(dir: &Path) -> std::io::Result<String> {
    Ok(log_files(dir)?
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect())
}

/// A config file that tries to move the locked key, sets the sibling the
/// user is allowed to set, and turns on size rotation with `level` as given.
fn write_config(path: &Path, log_dir: &Path, level: &str) -> std::io::Result<()> {
    rewrite(
        path,
        &format!(
            "[daemon]\npoll_seconds = 5\nlicense_tier = \"pirated\"\n\n\
             [logging]\nenabled = true\ndir = {}\nlevel = {}\nrotation = \"size\"\nmax_bytes = 4096\nkeep = 2\n",
            toml::Value::from(log_dir.to_string_lossy().to_string()),
            toml::Value::from(level.to_string()),
        ),
    )
}

fn main() -> Result<(), Box<dyn Error>> {
    // A throwaway config location — the test seam. A real daemon omits this
    // and lets Ignition resolve the platform path.
    let tmp = tempfile::tempdir()?;
    let config_path: PathBuf = tmp.path().join("config.toml");
    let log_dir = tmp.path().join("logs");
    println!("daemon: using temp config at {}", config_path.display());

    // The user's file tries to move the locked key (`license_tier`) and sets
    // its unlocked sibling (`poll_seconds`), and starts logging loud enough
    // that a size roll is easy to force in a few hundred lines.
    write_config(&config_path, &log_dir, "warn")?;

    // 1 + 2. Load through a `Reloadable` handle, locked fragment engaged, and
    // get the report back rather than a bare value — config loads before
    // logging exists, so nothing can be logged about it yet.
    let (handle, report): (Reloadable<DaemonConfig>, _) = Loader::new("daemonapp")
        .path_override(&config_path)
        .locked(DAEMON_LOCKED)
        .try_reloadable_reported()?;

    let cfg = handle.get();
    assert_eq!(
        cfg.daemon.license_tier, "enterprise",
        "the locked leaf wins over the user's file"
    );
    assert_eq!(
        cfg.daemon.poll_seconds, 5,
        "the sibling key in the same table stayed the user's to set"
    );
    assert_eq!(
        report.ignored_overrides,
        vec!["daemon.license_tier".to_string()],
        "exactly the locked leaf was reported, not its unlocked sibling"
    );
    println!(
        "daemon: loaded -> daemon.license_tier={:?} (locked), daemon.poll_seconds={} (user's)",
        cfg.daemon.license_tier, cfg.daemon.poll_seconds
    );

    // 3. *Now* logging exists, so the ignored override can actually go
    // somewhere — this is the whole point of handing back a report instead
    // of logging it inside the loader.
    let guard = logging::init("daemonapp", &cfg.logging)?;
    let level = guard.level_handle();
    assert_eq!(cfg.logging.rotation, Rotation::Size);
    assert_eq!(level.level(), Some("warn"));
    for key in &report.ignored_overrides {
        tracing::warn!(%key, "fixed by the application; your configured value is ignored");
    }
    println!(
        "daemon: warned about {} ignored override(s) — after logging::init, not before",
        report.ignored_overrides.len()
    );

    // 4. Force a size roll: at `warn`, these lines all clear the filter
    // regardless of the level in force, so the byte count climbs
    // deterministically past `max_bytes` several times over.
    for i in 0..400 {
        tracing::warn!(
            iteration = i,
            "a reasonably chatty daemon line to fill the file"
        );
    }
    let files = log_files(&log_dir)?;
    assert!(
        files.len() > 1,
        "size rotation must roll while the process runs: {files:?}"
    );
    assert_eq!(
        files.len(),
        cfg.logging.keep + 1,
        "retention runs at roll time, holding the count to keep + 1: {files:?}"
    );
    println!(
        "daemon: rolled to {} log file(s); retention held the count to keep+1={}",
        files.len(),
        cfg.logging.keep + 1
    );

    // 5. Live level change: an operator edits the file and pulls whatever
    // trigger the consumer owns — here, just calling reload() directly.
    tracing::info!("suppressed-before-reload");
    assert!(
        !all_log_text(&log_dir)?.contains("suppressed-before-reload"),
        "info is below the current `warn` level"
    );
    let files_before_reload = log_files(&log_dir)?.len();

    write_config(&config_path, &log_dir, "debug")?;

    // The two lines that are the whole of live `logging.level` (SPEC-02 §3.1).
    let reloaded = handle.reload()?;
    assert!(level.set_level(reloaded.logging.level.as_deref()));

    assert_eq!(level.level(), Some("debug"), "no re-init involved");
    assert_eq!(
        reloaded.daemon.license_tier, "enterprise",
        "the locked layer survives a reload, exactly as it survived the initial load"
    );
    assert_eq!(
        log_files(&log_dir)?.len(),
        files_before_reload,
        "a level change does not itself roll or touch the writer's current file"
    );

    tracing::debug!("visible-after-reload");
    let text = all_log_text(&log_dir)?;
    assert!(
        text.contains("visible-after-reload"),
        "debug is now above the reloaded `debug` level: {text}"
    );
    assert!(
        !text.contains("suppressed-before-reload"),
        "the pre-reload info line must still never have been recorded: {text}"
    );
    println!("daemon: reload picked up logging.level=debug live — no re-init, nothing lost");

    drop(guard);
    println!(
        "daemon: OK — locked value + ignored-override report + size rotation + live level composed end to end"
    );
    Ok(())
}
