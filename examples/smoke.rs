//! Consumer smoke test (PLAN §2, Phase 5).
//!
//! Proves the "consumer owns its schema, Ignition owns the mechanics" contract
//! end to end, against a throwaway temp config path (so no real user config is
//! touched):
//!
//! 1. Define an app-specific schema that embeds [`ignition::logging::LogConfig`].
//! 2. Load it (first run → defaults).
//! 3. Initialize logging from the loaded config and emit some events.
//! 4. Save a changed setting back, format-preserving.
//! 5. Reload and confirm the change round-tripped.
//!
//! Run with: `cargo run --example smoke`

use std::error::Error;
use std::path::PathBuf;

use ignition::config::Loader;
use ignition::logging::{self, LogConfig};
use serde::{Deserialize, Serialize};

/// The consumer's own config schema — Ignition never knows these keys.
#[derive(Debug, Serialize, Deserialize)]
struct AppConfig {
    theme: String,
    font_size: u8,
    // Ignition's shared sub-schema, controlled from the same file.
    #[serde(default)]
    logging: LogConfig,
}

impl Default for AppConfig {
    fn default() -> Self {
        Self {
            theme: "dark".to_string(),
            font_size: 13,
            logging: LogConfig::default(),
        }
    }
}

fn main() -> Result<(), Box<dyn Error>> {
    // A throwaway config location — the test seam. A real consumer omits this
    // and lets Ignition resolve the platform path.
    let tmp = tempfile::tempdir()?;
    let config_path: PathBuf = tmp.path().join("config.toml");
    let log_dir = tmp.path().join("logs");
    println!("smoke: using temp config at {}", config_path.display());

    // 1 + 2. Load — first run, no file yet, so we get defaults.
    let mut cfg: AppConfig = Loader::new("smokeapp").path_override(&config_path).load();
    // Point logging at our temp dir for this demo.
    cfg.logging.dir = Some(log_dir.clone());
    println!(
        "smoke: loaded defaults -> theme={:?}, font_size={}, logging.enabled={}",
        cfg.theme, cfg.font_size, cfg.logging.enabled
    );

    // 3. Initialize logging and emit events. Holding the guard keeps the log
    //    file open for the process lifetime.
    let _guard = logging::init("smokeapp", &cfg.logging)?;
    tracing::info!(theme = %cfg.theme, "application started");
    tracing::debug!("this is a debug line");
    tracing::warn!("something worth noting");

    // 4. Change a setting and persist it, preserving file formatting.
    cfg.theme = "solarized".to_string();
    cfg.font_size = 16;
    Loader::new("smokeapp")
        .path_override(&config_path)
        .save(&cfg)?;
    println!("smoke: saved theme=solarized, font_size=16");

    // 5. Reload from disk and confirm the round-trip.
    let reloaded: AppConfig = Loader::new("smokeapp").path_override(&config_path).load();
    println!(
        "smoke: reloaded -> theme={:?}, font_size={}",
        reloaded.theme, reloaded.font_size
    );
    assert_eq!(reloaded.theme, "solarized");
    assert_eq!(reloaded.font_size, 16);

    // Confirm a log file was actually written.
    let log_count = std::fs::read_dir(&log_dir)
        .map(|rd| {
            rd.filter_map(|e| e.ok())
                .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("log"))
                .count()
        })
        .unwrap_or(0);
    println!(
        "smoke: {log_count} log file(s) written to {}",
        log_dir.display()
    );
    assert!(log_count >= 1, "expected at least one log file");

    println!("smoke: OK — config + logging round-tripped end to end");
    Ok(())
}
