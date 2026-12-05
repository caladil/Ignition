//! Why a command did not do what was asked: AXI principle 6 (SPEC-03 §2–§3).
//!
//! Every failure has a **kind** an agent can branch on, a sentence a person can
//! read, the next commands worth trying, and an exit code. It goes to stderr,
//! never stdout, so a caller parsing stdout never receives an error dressed as
//! data.

use std::fmt::Write as _;
use std::process::ExitCode;

/// How the process exits (SPEC-03 §2). The table is Sudoku's (SPEC-05 §2),
/// which MyBooks adopted; Trends' 0/1/2 is the recorded divergence.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Exit {
    /// 0 — the command did what was asked.
    Ok,
    /// 1 — something failed while running: a file, a store, an unreadable input.
    Runtime,
    /// 2 — the command line itself was wrong: an unknown verb, flag or value.
    Usage,
    /// 3 — the thing asked about does not exist.
    NotFound,
    /// 4 — a credential is missing, invalid, expired or refused.
    Auth,
    /// 5 — a remote service could not be reached, or its TLS did not verify.
    Unreachable,
}

impl Exit {
    /// The process exit status.
    #[must_use]
    pub fn code(self) -> u8 {
        match self {
            Self::Ok => 0,
            Self::Runtime => 1,
            Self::Usage => 2,
            Self::NotFound => 3,
            Self::Auth => 4,
            Self::Unreachable => 5,
        }
    }
}

impl From<Exit> for ExitCode {
    /// So `fn main() -> ExitCode` can end with `failure.exit.into()`.
    fn from(exit: Exit) -> Self {
        Self::from(exit.code())
    }
}

/// A refusal, ready to render.
///
/// The fields are public so a consumer can read and test them. A `kind`
/// written directly, bypassing the constructors, is still normalized when
/// rendered: nothing but a `kebab-case` kind ever reaches stderr.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Failure {
    /// A stable `kebab-case` token an agent can branch on: `usage`,
    /// `unknown-field`, `no-match`, `unreachable`.
    pub kind: String,
    /// What went wrong, as one sentence.
    pub message: String,
    /// Next steps, each a concrete command or instruction.
    pub help: Vec<String>,
    /// How the process exits.
    pub exit: Exit,
}

impl Failure {
    /// A failure with no suggested next step.
    ///
    /// `kind` is normalized with [`kind_from`], so an upstream code can be
    /// passed as it came (`not_found` becomes `not-found`). Normalizing rather
    /// than asserting keeps the never-crash-a-surface rule (ADR-005 §4.1).
    pub fn new(kind: &str, message: impl Into<String>, exit: Exit) -> Self {
        Self {
            kind: kind_from(kind),
            message: message.into(),
            help: Vec::new(),
            exit,
        }
    }

    /// A usage error: `error[usage]`, exit 2.
    pub fn usage(message: impl Into<String>) -> Self {
        Self::new("usage", message, Exit::Usage)
    }

    /// An unknown `--fields` value: a usage error that names the known ones,
    /// so the agent can correct itself without reading help.
    pub fn unknown_field(given: &str, known: &[&str]) -> Self {
        Self::new(
            "unknown-field",
            format!(
                "unknown field \"{given}\"; known fields: {}",
                known.join(", ")
            ),
            Exit::Usage,
        )
    }

    /// Add a next step.
    #[must_use]
    pub fn help(mut self, step: impl Into<String>) -> Self {
        self.help.push(step.into());
        self
    }

    /// The text written to stderr: the error line, then the numbered steps.
    #[must_use]
    pub fn render(&self) -> String {
        let mut out = format!("error[{}]: {}\n", kind_from(&self.kind), self.message);
        for (i, step) in self.help.iter().enumerate() {
            let _ = writeln!(out, "help[{}]: {step}", i + 1);
        }
        out
    }
}

/// Whether `kind` is a well-formed error kind: lowercase ASCII words of
/// letters and digits joined by single hyphens (`no-match`, `usage`,
/// `bad-export2`). Sudoku's convention; Trends' `snake_case` is the recorded
/// divergence (SPEC-03 §3).
#[must_use]
pub fn is_kind(kind: &str) -> bool {
    !kind.is_empty()
        && kind.split('-').all(|word| {
            !word.is_empty()
                && word
                    .bytes()
                    .all(|b| b.is_ascii_lowercase() || b.is_ascii_digit())
        })
}

/// The kind an upstream code becomes (SPEC-03 §3.1):
///
/// 1. every run of characters other than ASCII letters and digits is one
///    hyphen, and none is kept at either end;
/// 2. an uppercase letter straight after a lowercase letter or a digit starts
///    a new word, so `NotFound` becomes `not-found` (a run of capitals stays
///    one word: `HTTPError` becomes `httperror`);
/// 3. letters are lowercased.
///
/// `not_found` becomes `not-found`, `TLS failure` becomes `tls-failure`, and a
/// kind that is already well formed comes back unchanged. A code with no
/// ASCII letter or digit at all becomes `unspecified`.
///
/// This is how a tool carries an API's or a parser's own code (Sudoku SPEC-05
/// §2, Trends ADR-013 §4.1) without breaking the family's casing.
#[must_use]
pub fn kind_from(code: &str) -> String {
    let mut kind = String::with_capacity(code.len() + 4);
    let mut gap = false;
    let mut after_lower = false;
    for c in code.chars() {
        if c.is_ascii_alphanumeric() {
            let new_word = gap || (c.is_ascii_uppercase() && after_lower);
            if new_word && !kind.is_empty() {
                kind.push('-');
            }
            gap = false;
            after_lower = c.is_ascii_lowercase() || c.is_ascii_digit();
            kind.push(c.to_ascii_lowercase());
        } else {
            gap = true;
            after_lower = false;
        }
    }
    if kind.is_empty() {
        "unspecified".to_owned()
    } else {
        kind
    }
}
