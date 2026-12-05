//! Output formats: terse lines by default, one JSON document on request
//! (AXI principle 1, SPEC-03 §6).

use serde::Serialize;

use super::failure::{Exit, Failure};

/// The output format chosen with `--format`: the pair every AXI tool offers.
///
/// A tool with a format of its own beyond these two (Trends' `csv`) keeps its
/// own switch and uses [`json_document`] for its JSON arm (ADR-005 §4.3). The
/// enum stays at two so a consumer's `match` on it stays exhaustive.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Format {
    /// Terse, line-oriented text, with hints.
    #[default]
    Text,
    /// Exactly one JSON document on stdout, with no hints.
    Json,
}

impl Format {
    /// The values `--format` accepts, for clap's `value_parser`.
    pub const NAMES: [&'static str; 2] = ["text", "json"];

    /// Parse a `--format` value. Anything else is a usage error that names
    /// the accepted values.
    ///
    /// # Errors
    ///
    /// [`Failure`] of kind `usage` for an unknown format.
    pub fn parse(name: &str) -> Result<Self, Failure> {
        match name {
            "text" => Ok(Self::Text),
            "json" => Ok(Self::Json),
            other => Err(Failure::usage(format!(
                "unknown format \"{other}\"; known formats: {}",
                Self::NAMES.join(", ")
            ))),
        }
    }
}

/// One JSON document on one line, followed by a newline: what `--format json`
/// prints.
///
/// # Errors
///
/// [`Failure`] of kind `internal`, exit 1, if the value cannot be serialised
/// (a map with non-string keys, say).
pub fn json_document<T: Serialize>(value: &T) -> Result<String, Failure> {
    serde_json::to_string(value)
        .map(|json| json + "\n")
        .map_err(|error| Failure::new("internal", error.to_string(), Exit::Runtime))
}
