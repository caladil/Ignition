//! Integration tests: exercise Ignition through its *public* API, the way an
//! external consumer (Tachyon) will — a separate crate linking `ignition`. The
//! in-crate unit tests cover internals; these confirm the surface is usable and
//! visible from outside, end to end, against temp paths only.

#![allow(clippy::unwrap_used, clippy::expect_used)]

use ignition::config::{LoadReport, Loader};
use ignition::logging::{self, LogConfig};
use serde::{Deserialize, Serialize};

#[derive(Debug, Serialize, Deserialize, PartialEq)]
struct ConsumerConfig {
    theme: String,
    font_size: u8,
    #[serde(default)]
    logging: LogConfig,
}

impl Default for ConsumerConfig {
    fn default() -> Self {
        Self {
            theme: "dark".into(),
            font_size: 13,
            logging: LogConfig::default(),
        }
    }
}

#[test]
fn load_degrades_then_save_round_trips_via_public_api() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");

    // No file yet -> defaults.
    let mut cfg: ConsumerConfig = Loader::new("consumer").path_override(&path).load();
    assert_eq!(cfg, ConsumerConfig::default());

    // Change and persist.
    cfg.theme = "gruvbox".into();
    cfg.font_size = 15;
    Loader::new("consumer")
        .path_override(&path)
        .save(&cfg)
        .expect("save");

    // Reload picks up the change.
    let reloaded: ConsumerConfig = Loader::new("consumer").path_override(&path).load();
    assert_eq!(reloaded.theme, "gruvbox");
    assert_eq!(reloaded.font_size, 15);
}

#[test]
fn try_load_surfaces_parse_error_via_public_api() {
    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(&path, "= not valid =\n").unwrap();

    let result = Loader::new("consumer")
        .path_override(&path)
        .try_load::<ConsumerConfig>();
    assert!(result.is_err(), "malformed file must surface an error");
}

/// The locked layer as an external consumer meets it (ticket `edf5a4` D): a
/// compile-time fragment beats both the user's file and `<APP>_` variables, the
/// ignored override comes back in the report for the consumer to warn about
/// after `logging::init`, and `save` never writes the locked key to disk.
#[test]
fn locked_layer_wins_and_is_never_saved_via_public_api() {
    const LOCKED: &str = "[logging]\nlevel = \"error\"\n";

    let tmp = tempfile::tempdir().unwrap();
    let path = tmp.path().join("config.toml");
    std::fs::write(
        &path,
        "theme = \"light\"\n\n[logging]\nlevel = \"trace\"\nkeep = 9\n",
    )
    .unwrap();

    let (cfg, report): (ConsumerConfig, LoadReport) = Loader::new("consumer")
        .path_override(&path)
        .env_prefix("CONSUMERX")
        .env_vars([("CONSUMERX_LOGGING__LEVEL", "debug")])
        .locked(LOCKED)
        .try_load_reported()
        .expect("load");

    assert_eq!(cfg.logging.level.as_deref(), Some("error"), "locked wins");
    assert_eq!(cfg.logging.keep, 9, "sibling key still the user's");
    assert_eq!(cfg.theme, "light", "unrelated file key survives");
    assert_eq!(report.ignored_overrides, vec!["logging.level".to_string()]);

    // A settings write must not stamp the locked value into the user's file.
    let out = tmp.path().join("written.toml");
    Loader::new("consumer")
        .path_override(&out)
        .locked(LOCKED)
        .save(&cfg)
        .expect("save");
    let written = std::fs::read_to_string(&out).unwrap();
    assert!(
        !written.contains("level"),
        "locked key was written to the user's file:\n{written}"
    );
    assert!(written.contains("keep"), "sibling key still written");
}

#[test]
fn disabled_logging_touches_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let logdir = tmp.path().join("logs");
    let cfg = LogConfig {
        enabled: false,
        dir: Some(logdir.clone()),
        ..Default::default()
    };
    let _guard = logging::init("consumer", &cfg).expect("disabled init");
    assert!(!logdir.exists(), "disabled logging created no directory");
}

#[test]
fn enabled_logging_writes_a_file() {
    // This integration test is its own binary, so installing a global
    // subscriber here does not collide with the library's unit tests.
    let tmp = tempfile::tempdir().unwrap();
    let logdir = tmp.path().join("logs");
    let cfg = LogConfig {
        enabled: true,
        dir: Some(logdir.clone()),
        keep: 3,
        level: Some("info".into()),
        ..Default::default()
    };
    let guard = logging::init("consumer", &cfg).expect("enabled init");
    tracing::info!("integration test event");

    let logs = std::fs::read_dir(&logdir)
        .unwrap()
        .filter_map(|e| e.ok())
        .filter(|e| e.path().extension().and_then(|x| x.to_str()) == Some("log"))
        .count();
    assert_eq!(logs, 1, "one log file written for this run");
    drop(guard);
}
