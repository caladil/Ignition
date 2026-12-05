//! Listings: counts first, truncation with a size hint, aligned columns, and
//! definitive empty states — AXI principles 3, 4 and 5 (SPEC-03 §4).
//!
//! A listing's text is its headline, its rows, then (when rows were held back)
//! the truncation line:
//!
//! ```text
//! 51 steps · r1c1..r9c9
//! …30 rows…
//! (showing 30 of 51 — use --all)
//! ```

use std::fmt::{Display, Write as _};

/// The line printed under a truncated listing:
/// `(showing 15 of 214 — use --all)`.
#[must_use]
pub fn truncation(shown: usize, total: usize) -> String {
    format!("(showing {shown} of {total} — use --all)")
}

/// The line printed under a truncated listing whose total is not known, only
/// that more rows exist: `(showing 200 of 201+ — use --all)`. For a tool that
/// reads a paged source and stops one row past its limit (Trends' readings).
#[must_use]
pub fn truncation_open(shown: usize) -> String {
    format!(
        "(showing {shown} of {}+ — use --all)",
        shown.saturating_add(1)
    )
}

/// Apply a default row limit. Returns the rows to print and, when some were
/// held back, the truncation line to print after them. `all` lifts the limit.
#[must_use]
pub fn limit<T>(rows: &[T], default: usize, all: bool) -> (&[T], Option<String>) {
    if all || rows.len() <= default {
        (rows, None)
    } else {
        (&rows[..default], Some(truncation(default, rows.len())))
    }
}

/// A count with its noun: `0 books`, `1 book`, `12 books`. Every listing's
/// headline starts with one, so an empty result is stated, never blank.
#[must_use]
pub fn count(n: usize, one: &str, many: &str) -> String {
    format!("{n} {}", if n == 1 { one } else { many })
}

/// A range, for a headline: `2026-09-01..2026-10-11`.
#[must_use]
pub fn range(first: impl Display, last: impl Display) -> String {
    format!("{first}..{last}")
}

/// A headline: its parts joined by ` · `, empty parts left out.
/// `headline(&[count(12, "game", "games"), range(a, b)])` is
/// `12 games · 2026-09-01..2026-10-11`.
#[must_use]
pub fn headline<S: AsRef<str>>(parts: &[S]) -> String {
    parts
        .iter()
        .map(AsRef::as_ref)
        .filter(|part| !part.is_empty())
        .collect::<Vec<_>>()
        .join(" · ")
}

/// Rows as columns separated by two spaces, padded to line up. The last column
/// is never padded, so no line ends in spaces. Widths count characters.
#[must_use]
pub fn aligned(rows: &[Vec<String>]) -> String {
    let columns = rows.iter().map(Vec::len).max().unwrap_or(0);
    let widths: Vec<usize> = (0..columns)
        .map(|c| {
            rows.iter()
                .filter_map(|row| row.get(c))
                .map(|cell| cell.chars().count())
                .max()
                .unwrap_or(0)
        })
        .collect();
    let mut out = String::new();
    for row in rows {
        let last = row.len().saturating_sub(1);
        for (c, cell) in row.iter().enumerate() {
            out.push_str(cell);
            if c < last {
                let pad = widths[c] - cell.chars().count() + 2;
                out.push_str(&" ".repeat(pad));
            }
        }
        let _ = writeln!(out);
    }
    out
}
