//! Integration test for the daemon-shaped logging contract (v0.3.0).
//!
//! The unit tests in `src/logging.rs` drive the writer directly; this one goes
//! through the *public* API with a real global subscriber installed, which is
//! the only way to prove the two things a long-lived consumer depends on:
//!
//! * `logging.level` can be changed on a running process and takes effect
//!   immediately (ticket `c38eec`);
//! * under `rotation = "size"` the process rolls *and prunes* without ever
//!   restarting — the defect ticket `77096b` names.
//!
//! It lives in its own test binary because `set_global_default` succeeds once
//! per process, and `tests/public_api.rs` already spends that one shot.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use std::path::Path;

use ignition::logging::{self, LogConfig, Rotation};

/// Every log file in `dir`, oldest-first by name.
fn log_files(dir: &Path) -> Vec<std::path::PathBuf> {
    let mut found: Vec<_> = std::fs::read_dir(dir)
        .unwrap()
        .filter_map(|e| e.ok().map(|e| e.path()))
        .filter(|p| p.extension().and_then(|x| x.to_str()) == Some("log"))
        .collect();
    found.sort();
    found
}

/// Everything logged so far, across however many files have been rolled.
fn all_log_text(dir: &Path) -> String {
    log_files(dir)
        .iter()
        .filter_map(|p| std::fs::read_to_string(p).ok())
        .collect()
}

#[test]
fn daemon_shape_reloads_level_and_rolls_on_size() {
    let tmp = tempfile::tempdir().unwrap();
    let logdir = tmp.path().join("logs");
    let cfg = LogConfig {
        enabled: true,
        dir: Some(logdir.clone()),
        keep: 2,
        level: Some("warn".into()),
        rotation: Rotation::Size,
        max_bytes: 4096,
    };

    let guard = logging::init("daemonapp", &cfg).expect("enabled init");
    let level = guard.level_handle();
    assert!(level.is_active(), "the reload seam is installed at init");
    assert_eq!(level.level(), Some("warn"));

    // At `warn`, an info event is not recorded.
    tracing::info!("suppressed-at-warn");
    tracing::warn!("kept-at-warn");
    let text = all_log_text(&logdir);
    assert!(text.contains("kept-at-warn"), "{text}");
    assert!(!text.contains("suppressed-at-warn"), "{text}");

    // Change the level on the running process — no re-`init`, no new file.
    let before = log_files(&logdir).len();
    assert!(level.set_level(Some("debug")), "level swap succeeded");
    assert_eq!(level.level(), Some("debug"));
    tracing::info!("visible-after-reload");
    tracing::debug!("debug-after-reload");
    let text = all_log_text(&logdir);
    assert!(text.contains("visible-after-reload"), "{text}");
    assert!(text.contains("debug-after-reload"), "{text}");
    assert_eq!(
        log_files(&logdir).len(),
        before,
        "a level change does not touch the writer or the current file"
    );

    // Now outgrow `max_bytes` several times over, still without restarting.
    for i in 0..400 {
        tracing::info!(
            iteration = i,
            "a reasonably chatty daemon line to fill the file"
        );
    }

    let files = log_files(&logdir);
    assert!(
        files.len() > 1,
        "size rotation must roll while the process runs: {files:?}"
    );
    assert_eq!(
        files.len(),
        cfg.keep + 1,
        "retention runs at roll time, so keep+1 files survive: {files:?}"
    );

    drop(guard);
}
