//! What a hook hands back: its result file and its exit file.

use serde::{Deserialize, Serialize};

use crate::{HookError, one_line};

/// The most characters of a result's text a host passes on; [`cut_text`]
/// cuts at it.
pub const TEXT_MAX: usize = 16_000;

/// The most follow-up steps a host passes on; [`HookResult::follow_up_steps`]
/// keeps the first ones.
pub const FOLLOW_UP_MAX: usize = 9;

/// The most options a closing question offers.
pub const THEN_ASKS_OPTIONS_MAX: usize = 4;

/// The longest one-line field of a closing question: its title and each label.
pub const TITLE_MAX: usize = 120;

/// The file a hook may write at its `result` path. Every field may be left
/// out or `null`; an unknown one makes the file not valid.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct HookResult {
    /// What it did, in words, for whoever asked.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub text: Option<String>,
    /// Any JSON, for an asker that reads data.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub data: Option<serde_json::Value>,
    /// Steps still to do after the run, each one line.
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    pub follow_up: Vec<String>,
    /// A closing question about what the run actually did.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub then_asks: Option<ThenAsks>,
    /// State for the host to keep and hand to the hook's next run
    /// ([`crate::Input::state`]).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub state: Option<serde_json::Map<String, serde_json::Value>>,
}

crate::map_only!(HookResult, "a result");

impl HookResult {
    /// The follow-up steps a host passes on: each trimmed, the empty ones
    /// dropped, at most [`FOLLOW_UP_MAX`].
    #[must_use]
    pub fn follow_up_steps(&self) -> Vec<String> {
        self.follow_up
            .iter()
            .map(|s| s.trim().to_string())
            .filter(|s| !s.is_empty())
            .take(FOLLOW_UP_MAX)
            .collect()
    }
}

/// `text` cut to [`TEXT_MAX`] characters, with `\n[cut short]` when it was.
#[must_use]
pub fn cut_text(text: &str) -> String {
    if text.chars().count() > TEXT_MAX {
        text.chars().take(TEXT_MAX).collect::<String>() + "\n[cut short]"
    } else {
        text.to_string()
    }
}

/// A result file as read: absent or blank, valid, or not valid with why.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ResultRead {
    /// No file, or only whitespace (and a byte-order mark).
    Missing,
    /// A valid result.
    Valid(HookResult),
    /// Not a valid result: not JSON, an unknown field, a value of the wrong
    /// type. Only the exit code is known.
    Invalid(String),
}

impl ResultRead {
    /// Read a result file's text, if there is one.
    #[must_use]
    pub fn parse(raw: Option<&str>) -> Self {
        let Some(raw) = raw
            .map(|r| r.trim_start_matches('\u{feff}'))
            .filter(|r| !r.trim().is_empty())
        else {
            return Self::Missing;
        };
        match serde_json::from_str::<HookResult>(raw) {
            Ok(r) => Self::Valid(r),
            Err(e) => Self::Invalid(e.to_string()),
        }
    }
}

/// A closing question: asked once the run ends, however it ended, so a hook
/// that needs a person's eyes on what it did asks on its own run. One option
/// is chosen, and a note may be added unless `notes` is false.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct ThenAsks {
    /// The question: one line.
    pub title: String,
    /// `[value, label]` pairs, 2 to [`THEN_ASKS_OPTIONS_MAX`].
    #[serde(deserialize_with = "pairs")]
    pub options: Vec<(String, String)>,
    /// The option the hook suggests, one of the values.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub recommended: Option<String>,
    /// Whether a note may be added. True unless written false.
    #[serde(default = "yes")]
    pub notes: bool,
}

crate::map_only!(ThenAsks, "a closing question");

fn yes() -> bool {
    true
}

/// `[value, label]` pairs, each exactly two strings, in any format: TOML would
/// read a longer array into a pair by dropping the rest, so the length is
/// checked here.
fn pairs<'de, D: serde::Deserializer<'de>>(d: D) -> Result<Vec<(String, String)>, D::Error> {
    let raw: Vec<Vec<String>> = Vec::deserialize(d)?;
    raw.into_iter()
        .map(|o| match <[String; 2]>::try_from(o) {
            Ok([value, label]) => Ok((value, label)),
            Err(o) => Err(serde::de::Error::custom(format!(
                "an option is [value, label]; one has {} parts",
                o.len()
            ))),
        })
        .collect()
}

/// Why a closing question isn't valid.
#[derive(Debug, Clone, PartialEq, Eq, thiserror::Error)]
pub enum ThenAsksError {
    /// The title isn't one line of 1 to [`TITLE_MAX`] characters.
    #[error("`then_asks.title` is the question: one line of 1 to {TITLE_MAX} characters")]
    Title,
    /// Not 2 to [`THEN_ASKS_OPTIONS_MAX`] options; the count it has.
    #[error(
        "`then_asks.options` has 2 to {THEN_ASKS_OPTIONS_MAX} [value, label] pairs; it has {0}"
    )]
    OptionCount(usize),
    /// An option's value is blank or holds a control character.
    #[error("each of `then_asks.options` needs a value, on one line; {0:?} isn't one")]
    Value(String),
    /// A value given twice.
    #[error("`then_asks.options` has `{0}` twice")]
    Twice(String),
    /// The label of the option with this value isn't one line of 1 to
    /// [`TITLE_MAX`] characters.
    #[error("the option `{0}` needs a label: one line of 1 to {TITLE_MAX} characters")]
    Label(String),
    /// `recommended` isn't one of the values.
    #[error("`then_asks.recommended` is `{0}`, which isn't one of its options")]
    Recommended(String),
}

impl ThenAsks {
    /// The label of the option `value`, or `value` itself.
    #[must_use]
    pub fn label<'a>(&'a self, value: &'a str) -> &'a str {
        self.options
            .iter()
            .find(|(v, _)| v == value)
            .map_or(value, |(_, l)| l.as_str())
    }

    /// A one-line title, 2 to 4 options with values and labels on one line
    /// each, no value twice, and `recommended` one of them.
    ///
    /// # Errors
    /// The first problem found.
    pub fn check(&self) -> Result<(), ThenAsksError> {
        if !one_line(&self.title, TITLE_MAX) {
            return Err(ThenAsksError::Title);
        }
        if !(2..=THEN_ASKS_OPTIONS_MAX).contains(&self.options.len()) {
            return Err(ThenAsksError::OptionCount(self.options.len()));
        }
        let mut seen = std::collections::HashSet::new();
        for (value, label) in &self.options {
            if value.trim().is_empty() || value.chars().any(char::is_control) {
                return Err(ThenAsksError::Value(value.clone()));
            }
            if !seen.insert(value.as_str()) {
                return Err(ThenAsksError::Twice(value.clone()));
            }
            if !one_line(label, TITLE_MAX) {
                return Err(ThenAsksError::Label(value.clone()));
            }
        }
        if let Some(r) = &self.recommended
            && !seen.contains(r.as_str())
        {
            return Err(ThenAsksError::Recommended(r.clone()));
        }
        Ok(())
    }
}

/// `exit.json`: how the run ended, written whole and last.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct ExitFile {
    /// The script's exit code.
    pub exit: i32,
}

crate::map_only!(ExitFile, "an exit file");

impl ExitFile {
    /// Read an exit file (a leading byte-order mark skipped).
    ///
    /// # Errors
    /// [`HookError::Invalid`]: not exactly `{"exit": <a 32-bit integer>}`.
    pub fn parse(raw: &str) -> Result<Self, HookError> {
        serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| HookError::Invalid(format!("the run's exit file isn't valid: {e}")))
    }
}
