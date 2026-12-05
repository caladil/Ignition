//! Next steps after a result: AXI principle 9, contextual disclosure
//! (SPEC-03 §5).

use std::fmt::Write as _;

/// The `help[n]:` lines printed after a result.
///
/// Each names a command and, optionally, what it does. The descriptions line
/// up in one column three spaces after the longest described command:
///
/// ```text
/// help[1]: tool profile            taste, pre-computed
/// help[2]: tool authors <names…>   check a list against the library
/// help[3]: tool --help
/// ```
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct Hints {
    steps: Vec<(String, String)>,
}

impl Hints {
    /// No hints yet.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// Add a command and what it does. An empty description prints the
    /// command alone.
    #[must_use]
    pub fn hint(mut self, command: impl Into<String>, what: impl Into<String>) -> Self {
        self.steps.push((command.into(), what.into()));
        self
    }

    /// Whether there are no hints.
    #[must_use]
    pub fn is_empty(&self) -> bool {
        self.steps.is_empty()
    }

    /// The rendered lines, each ending in a newline. Empty when there are no
    /// hints. Widths count characters, not bytes, so `…` lines up.
    #[must_use]
    pub fn render(&self) -> String {
        let width = self
            .steps
            .iter()
            .filter(|(_, what)| !what.is_empty())
            .map(|(command, _)| command.chars().count())
            .max()
            .unwrap_or(0);
        let mut out = String::new();
        for (i, (command, what)) in self.steps.iter().enumerate() {
            if what.is_empty() {
                let _ = writeln!(out, "help[{}]: {command}", i + 1);
            } else {
                let pad = width - command.chars().count() + 3;
                let _ = writeln!(out, "help[{}]: {command}{}{what}", i + 1, " ".repeat(pad));
            }
        }
        out
    }
}
