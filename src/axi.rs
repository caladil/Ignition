//! The agent-facing CLI surface — see `docs/ADR-005` (why) and `docs/SPEC-03`
//! (the exact forms). Behind the `axi` feature.
//!
//! How a command line built for agents reports results, refusals and next
//! steps, after the ten AXI principles (Kun Chen, *AXI: Agent eXperience
//! Interface*). Lifted from MyBooks' `mybooks-axi`, which was written to become
//! this module, so the maintainer's tools speak one dialect instead of three:
//!
//! - **Failures** render to stderr as `error[<kind>]: <message>` followed by
//!   numbered `help[n]:` lines, with a stable exit code ([`Failure`], [`Exit`]).
//!   Kinds are `kebab-case`; an upstream code in another casing is normalized
//!   ([`kind_from`]).
//! - **Hints** after a result name the next useful commands ([`Hints`]).
//! - **Listings** open with a count, truncate with a size hint, and state an
//!   empty result instead of printing nothing ([`listing`]).
//! - **Formats**: terse lines by default, one JSON document on request
//!   ([`Format`], [`json_document`]).
//! - **Usage errors** from clap become `error[usage]` and exit 2; help and
//!   version are results on stdout ([`from_clap`]). Nothing ever prompts.
//!
//! It does no I/O. Every function returns text; the binary prints it. That is
//! what makes the conformance suite (`tests/axi_conformance.rs`) runnable
//! without a process.
//!
//! ```
//! use ignition::axi::{ClapOutcome, Exit, Failure, Hints, from_clap};
//! use std::process::ExitCode;
//!
//! fn run(name: &str) -> Result<String, Failure> {
//!     if name == "wieght" {
//!         return Err(Failure::new("no-match", "no stream called \"wieght\"", Exit::NotFound)
//!             .help("tool streams"));
//!     }
//!     let hints = Hints::new().hint("tool streams", "every stream, with its freshness");
//!     Ok(format!("1 stream\n{name}\n{}", hints.render()))
//! }
//!
//! fn main() -> ExitCode {
//!     let command = clap::Command::new("tool").arg(clap::Arg::new("name").required(true));
//!     let matches = match command.try_get_matches_from(["tool", "weight"]) {
//!         Ok(matches) => matches,
//!         Err(error) => {
//!             return match from_clap(&error, "tool") {
//!                 ClapOutcome::Print(text) => {
//!                     print!("{text}");
//!                     ExitCode::SUCCESS
//!                 }
//!                 ClapOutcome::Refuse(failure) => {
//!                     eprint!("{}", failure.render());
//!                     failure.exit.into()
//!                 }
//!             };
//!         }
//!     };
//!     let name = matches.get_one::<String>("name").map_or("", String::as_str);
//!     match run(name) {
//!         Ok(text) => {
//!             print!("{text}");
//!             Exit::Ok.into()
//!         }
//!         Err(failure) => {
//!             eprint!("{}", failure.render());
//!             failure.exit.into()
//!         }
//!     }
//! }
//! ```

mod clap_errors;
mod failure;
mod format;
mod hints;
pub mod listing;

pub use clap_errors::{ClapOutcome, from_clap};
pub use failure::{Exit, Failure, is_kind, kind_from};
pub use format::{Format, json_document};
pub use hints::Hints;
