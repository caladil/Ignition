//! Integration test for the config half of ticket `c38eec` A: a `Reloadable`
//! handle driving a **live** `logging.level` change.
//!
//! This is the end-to-end claim the ticket rests on — *"changing the log level
//! to diagnose a 3 a.m. failure"* without stopping the service. Proving it needs
//! a real global subscriber, so it lives in its own test binary:
//! `set_global_default` succeeds once per process, and `tests/public_api.rs` and
//! `tests/daemon_logging.rs` each already spend that one shot.
//!
//! It is deliberately close to the shape `examples/daemon.rs` will take.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use ignition::config::{Loader, Reloadable};
use ignition::logging::{self, LogConfig};
use serde::{Deserialize, Serialize};

#[derive(Debug, Default, Serialize, Deserialize)]
struct DaemonConfig {
    #[serde(default)]
    poll_seconds: u64,
    #[serde(default)]
    logging: LogConfig,
}

/// Everything logged so far, across however many files exist.
fn all_log_text(dir: &Path) -> String {
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("log"))
        .collect();
    files.sort();
    files
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect()
}

/// Replace the config file in one step, so a reload can never read it
/// half-written.
fn rewrite(path: &Path, contents: &str) {
    let tmp = path.with_extension("toml.tmp");
    std::fs::write(&tmp, contents).unwrap();
    std::fs::rename(&tmp, path).unwrap();
}

#[test]
fn a_config_reload_changes_the_live_log_level_without_reinit() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    let logdir = tmp.path().join("logs");

    rewrite(
        &path,
        &format!(
            "poll_seconds = 30\n\n[logging]\nenabled = true\ndir = {}\nlevel = \"warn\"\n",
            toml::Value::from(logdir.to_string_lossy().to_string())
        ),
    );

    // Startup: load once into a handle, then init logging from it.
    let handle: Reloadable<DaemonConfig> = Loader::new("reloadapp")
        .path_override(&path)
        .try_reloadable()
        .expect("initial load");
    assert_eq!(handle.get().poll_seconds, 30);

    let guard = logging::init("reloadapp", &handle.get().logging).expect("enabled init");
    let level = guard.level_handle();
    assert_eq!(level.level(), Some("warn"));

    tracing::info!("suppressed-at-warn");
    tracing::warn!("kept-at-warn");
    let text = all_log_text(&logdir);
    assert!(text.contains("kept-at-warn"), "{text}");
    assert!(!text.contains("suppressed-at-warn"), "{text}");

    // The operator edits the file and pulls whatever trigger the consumer owns.
    rewrite(
        &path,
        &format!(
            "poll_seconds = 5\n\n[logging]\nenabled = true\ndir = {}\nlevel = \"debug\"\n",
            toml::Value::from(logdir.to_string_lossy().to_string())
        ),
    );

    let files_before = all_log_text(&logdir).len();

    // The two lines that are the whole of live `logging.level`.
    let cfg = handle.reload().expect("reload");
    assert!(level.set_level(cfg.logging.level.as_deref()));

    assert_eq!(level.level(), Some("debug"), "no re-`init` involved");
    assert_eq!(handle.get().poll_seconds, 5, "the rest of C reloaded too");

    tracing::info!("visible-after-reload");
    tracing::debug!("debug-after-reload");
    let text = all_log_text(&logdir);
    assert!(text.contains("visible-after-reload"), "{text}");
    assert!(text.contains("debug-after-reload"), "{text}");
    assert!(
        text.len() > files_before,
        "the same log file kept being appended to"
    );

    // A reload into a broken file keeps the daemon on its last good config —
    // and, crucially, leaves the live level exactly where it was.
    rewrite(&path, "this is = = not valid toml\n");
    assert!(handle.reload().is_err(), "the error is surfaced");
    assert_eq!(handle.get().poll_seconds, 5, "last good value kept");
    assert_eq!(level.level(), Some("debug"), "the live level is untouched");
    tracing::debug!("still-logging-after-a-failed-reload");
    assert!(
        all_log_text(&logdir).contains("still-logging-after-a-failed-reload"),
        "the process keeps running and keeps logging"
    );

    drop(guard);
}
