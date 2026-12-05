//! clap's errors, in the AXI form: AXI principles 6 and 10 (SPEC-03 §7).
//!
//! clap reports `--help` and `--version` as errors; those are results and go
//! to stdout with exit 0. Everything else (an unknown verb, flag or value, a
//! missing argument, a group run without its verb) is `error[usage]` on stderr
//! with exit 2, and a hint to the program's help. Nothing ever prompts.

use clap::error::ErrorKind;

use super::failure::Failure;

/// What a clap parse error means for the process.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum ClapOutcome {
    /// Help or version text: print it on stdout and exit 0.
    Print(String),
    /// A usage error: render it on stderr and exit with its code.
    Refuse(Failure),
}

/// Map a clap error for `program` (the binary's name, used in the hint).
#[must_use]
pub fn from_clap(error: &clap::Error, program: &str) -> ClapOutcome {
    // Help shown because a verb was missing is still a refusal: the agent
    // asked for something incomplete (Sudoku `puzzle_without_a_verb_is_a_usage_error`).
    // clap reports that as `DisplayHelpOnMissingArgumentOrSubcommand`, which
    // is not matched here.
    if matches!(
        error.kind(),
        ErrorKind::DisplayHelp | ErrorKind::DisplayVersion
    ) {
        return ClapOutcome::Print(error.render().to_string());
    }
    let rendered = error.render().to_string();
    let mut lines = rendered.lines();
    let first = lines.next().unwrap_or_default();
    let mut message = first.strip_prefix("error: ").unwrap_or(first).to_owned();
    // "the following required arguments were not provided:" names them on
    // the indented lines after it; the first line alone named nothing.
    if message.ends_with(':') {
        let named: Vec<&str> = lines
            .take_while(|l| l.starts_with(char::is_whitespace) && !l.trim().is_empty())
            .map(str::trim)
            .collect();
        if !named.is_empty() {
            message = format!("{message} {}", named.join(", "));
        }
    }
    ClapOutcome::Refuse(Failure::usage(message).help(format!("{program} --help")))
}
