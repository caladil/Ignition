//! # Ignition
//!
//! An opinionated personal Rust library that captures one maintainer's
//! conventions for two pieces of foundational plumbing every app re-needs:
//!
//! * [`config`] — strongly-typed, layered configuration over a consumer's own
//!   `serde` schema, on Ignition's own merge over [`toml_edit`]. Defaults ←
//!   user file ← environment ← a compile-time locked fragment, deep-merged per
//!   field, degrading to defaults rather than crashing.
//! * [`logging`] — structured, level-filtered logging built on [`tracing`],
//!   with a global on/off switch, a log directory next to the config file, and
//!   count-based "current + previous N" retention.
//! * [`update`] — config-driven self-update: reinstall a consumer's binaries
//!   from a local checkout (`cargo install --path`) or a remote git repo's
//!   latest tag, with Windows self-replacement handled (`docs/ADR-002`).
//! * [`cli`] — a standard CLI surface (help / version / update) built on
//!   [`clap`], where each command is spelled as a verb, a flag, both, or off,
//!   and the consumer composes its own arguments alongside (`docs/ADR-002`).
//! * `axi` (feature `axi`) — how a command line built for agents reports
//!   results, refusals and next steps: `error[<kind>]` with numbered
//!   `help[n]:` lines, one exit-code table, listings that state their count
//!   and truncation, `--format json`, and clap's errors as `error[usage]`
//!   (`docs/ADR-005`, `docs/SPEC-03`).
//!
//! The design principle across all of them: **the consumer owns the *what* (its
//! schema, its switches, its binary list, its verbs); Ignition owns the *how*
//! (loading, layering, paths, rotation, degradation, install mechanics, the
//! shape of what a CLI prints).** Ignition is
//! the holding ground for the maintainer's opinions on how Rust systems should
//! work — see `docs/ADR-001` (foundations) and `docs/ADR-002` (charter
//! widening), with the per-subsystem contracts in `docs/SPEC-*`.
//!
//! ## Quick start
//!
//! ```no_run
//! use serde::{Deserialize, Serialize};
//!
//! #[derive(Serialize, Deserialize, Default)]
//! struct MyConfig {
//!     theme: String,
//!     #[serde(default)]
//!     logging: ignition::logging::LogConfig,
//! }
//!
//! let cfg: MyConfig = ignition::config::load("myapp");
//! let _guard = ignition::logging::init("myapp", &cfg.logging);
//! tracing::info!("started");
//! ```

#[cfg(feature = "axi")]
pub mod axi;
pub mod cli;
pub mod config;
pub mod logging;
pub mod update;
