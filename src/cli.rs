//! Standard CLI surface — see `docs/ADR-002`.
//!
//! A reusable surface for the commands every tool re-needs — **help**,
//! **version**, and **update** — built on [`clap`]. Each is spelled
//! independently as a [`Surface`]: a verb (`app update`), a flag
//! (`app --update`), both, or off. The consumer enables only what it needs and
//! adds its own arguments and subcommands alongside; [`Cli::dispatch`] either
//! handles a standard command or returns [`Outcome::Passthrough`] so the
//! consumer owns everything else.
//!
//! ```no_run
//! use ignition::cli::{Cli, Outcome, Surface};
//! use ignition::update::{Binary, UpdateConfig};
//!
//! # #[derive(Default)]
//! # struct MyConfig { update: UpdateConfig }
//! # let cfg = MyConfig::default();
//! let cli = Cli::new("tachyon")
//!     .version(env!("CARGO_PKG_VERSION"))
//!     .about("A fast Markdown viewer")
//!     .update(Surface::Both, vec![Binary::with_feature("tachyon", "desktop")]);
//!
//! // Add the consumer's own arguments to Ignition's standard surface.
//! let command = cli.command().arg(clap::Arg::new("file").index(1).value_name("FILE"));
//! let matches = command.get_matches();
//!
//! match cli.dispatch(&matches, &cfg.update)? {
//!     Outcome::Handled => {} // a standard command ran (help/version/update)
//!     Outcome::Passthrough => {
//!         let _file = matches.get_one::<String>("file"); // the consumer's job
//!     }
//! }
//! # Ok::<(), ignition::update::UpdateError>(())
//! ```
//!
//! `--help`/`--version` are clap's own flags: when their [`Surface`] includes a
//! flag, clap prints and exits during `get_matches()`, so they never reach
//! `dispatch`. Only the `update` action and the `version`/`update` *verbs* are
//! dispatched here.

use clap::{Arg, ArgAction, ArgMatches, Command};

use crate::update::{self, Binary, UpdateConfig, UpdateError};

/// How a standard command is spelled on the command line.
///
/// `Off` omits it entirely; `Verb` is a subcommand (`app update`); `Flag` is a
/// long flag (`app --update`, plus clap's `-h`/`-V` for help/version); `Both`
/// accepts either.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Surface {
    /// The command is not available.
    #[default]
    Off,
    /// A subcommand: `app update`.
    Verb,
    /// A flag: `app --update`.
    Flag,
    /// Either spelling is accepted.
    Both,
}

impl Surface {
    /// Whether this surface exposes a verb (subcommand) spelling.
    #[must_use]
    pub fn has_verb(self) -> bool {
        matches!(self, Self::Verb | Self::Both)
    }

    /// Whether this surface exposes a flag spelling.
    #[must_use]
    pub fn has_flag(self) -> bool {
        matches!(self, Self::Flag | Self::Both)
    }
}

/// What [`Cli::dispatch`] concluded.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Outcome {
    /// A standard command (help / version / update) ran; the consumer should
    /// exit without doing its own work.
    Handled,
    /// No standard command matched; the consumer owns `matches`.
    Passthrough,
}

/// A builder for a tool's standard CLI surface.
///
/// Defaults keep the common case trivial: `help` as `Both` (clap's `--help`
/// plus a `help` subcommand), `version` as a `Flag` (clap's `--version`), and
/// `update` `Off` until [`Cli::update`] enables it.
#[derive(Debug, Clone)]
pub struct Cli {
    name: String,
    version: String,
    about: Option<String>,
    help: Surface,
    version_surface: Surface,
    update_surface: Surface,
    binaries: Vec<Binary>,
}

impl Cli {
    /// Start a surface for a tool named `name`.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            version: String::new(),
            about: None,
            help: Surface::Both,
            version_surface: Surface::Flag,
            update_surface: Surface::Off,
            binaries: Vec::new(),
        }
    }

    /// Set the version string (typically `env!("CARGO_PKG_VERSION")`), used by
    /// both the `--version` flag and the `version` verb.
    #[must_use]
    pub fn version(mut self, version: impl Into<String>) -> Self {
        self.version = version.into();
        self
    }

    /// Set the one-line about text shown in help.
    #[must_use]
    pub fn about(mut self, about: impl Into<String>) -> Self {
        self.about = Some(about.into());
        self
    }

    /// Choose how `help` is spelled (default [`Surface::Both`]).
    #[must_use]
    pub fn help_surface(mut self, surface: Surface) -> Self {
        self.help = surface;
        self
    }

    /// Choose how `version` is spelled (default [`Surface::Flag`]).
    #[must_use]
    pub fn version_surface(mut self, surface: Surface) -> Self {
        self.version_surface = surface;
        self
    }

    /// Enable `update` with the given surface and the binaries to (re)install.
    /// The install source is supplied at [`dispatch`](Cli::dispatch) time from
    /// the consumer's loaded [`UpdateConfig`].
    #[must_use]
    pub fn update(mut self, surface: Surface, binaries: Vec<Binary>) -> Self {
        self.update_surface = surface;
        self.binaries = binaries;
        self
    }

    /// Build the [`clap::Command`] carrying the declared standard surface. The
    /// consumer extends the returned command with its own args/subcommands
    /// before parsing.
    #[must_use]
    pub fn command(&self) -> Command {
        let mut cmd = Command::new(self.name.clone());
        if !self.version.is_empty() {
            cmd = cmd.version(self.version.clone());
        }
        if let Some(about) = &self.about {
            cmd = cmd.about(about.clone());
        }

        // clap owns the --help / --version flags; suppress them where the
        // surface excludes a flag spelling.
        if !self.help.has_flag() {
            cmd = cmd.disable_help_flag(true);
        }
        if !self.version_surface.has_flag() {
            cmd = cmd.disable_version_flag(true);
        }
        // clap auto-adds a `help` subcommand when subcommands exist; suppress it
        // where the help surface excludes a verb.
        if !self.help.has_verb() {
            cmd = cmd.disable_help_subcommand(true);
        }

        if self.update_surface.has_flag() {
            cmd = cmd.arg(
                Arg::new("update")
                    .long("update")
                    .action(ArgAction::SetTrue)
                    .help("Update to the latest version"),
            );
        }
        if self.version_surface.has_verb() {
            cmd = cmd.subcommand(Command::new("version").about("Print version information"));
        }
        if self.update_surface.has_verb() {
            cmd = cmd.subcommand(Command::new("update").about("Update to the latest version"));
        }
        cmd
    }

    /// Handle any standard command present in `matches`, using `update_config`
    /// as the install source for `update`. Returns [`Outcome::Passthrough`] when
    /// nothing standard matched, so the consumer runs its own logic.
    ///
    /// `--help`/`--version` are handled by clap during parsing and never reach
    /// here. `update_config` is ignored unless an `update` action is present.
    ///
    /// # Errors
    ///
    /// Propagates [`UpdateError`] from a failed `update` (no source configured,
    /// a `cargo install` failure, etc.).
    pub fn dispatch(
        &self,
        matches: &ArgMatches,
        update_config: &UpdateConfig,
    ) -> Result<Outcome, UpdateError> {
        // The `--update` flag.
        if self.update_surface.has_flag() && matches.get_flag("update") {
            self.run_update(update_config)?;
            return Ok(Outcome::Handled);
        }
        // The `update` / `version` verbs.
        match matches.subcommand() {
            Some(("update", _)) if self.update_surface.has_verb() => {
                self.run_update(update_config)?;
                Ok(Outcome::Handled)
            }
            Some(("version", _)) if self.version_surface.has_verb() => {
                self.print_version();
                Ok(Outcome::Handled)
            }
            _ => Ok(Outcome::Passthrough),
        }
    }

    fn print_version(&self) {
        println!("{} {}", self.name, self.version);
    }

    fn run_update(&self, config: &UpdateConfig) -> Result<(), UpdateError> {
        let report = update::run(config, &self.binaries)?;
        println!(
            "updated {} from {}",
            report.binaries.join(", "),
            report.source
        );
        Ok(())
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn surface_predicates() {
        assert!(Surface::Verb.has_verb() && !Surface::Verb.has_flag());
        assert!(Surface::Flag.has_flag() && !Surface::Flag.has_verb());
        assert!(Surface::Both.has_verb() && Surface::Both.has_flag());
        assert!(!Surface::Off.has_verb() && !Surface::Off.has_flag());
    }

    fn tachyon_cli() -> Cli {
        Cli::new("tachyon")
            .version("0.1.0")
            .about("A fast Markdown viewer")
            .update(
                Surface::Both,
                vec![Binary::with_feature("tachyon", "desktop")],
            )
    }

    #[test]
    fn update_verb_is_parsed() {
        let m = tachyon_cli()
            .command()
            .try_get_matches_from(["tachyon", "update"])
            .unwrap();
        assert_eq!(m.subcommand_name(), Some("update"));
    }

    #[test]
    fn update_flag_is_parsed() {
        let m = tachyon_cli()
            .command()
            .try_get_matches_from(["tachyon", "--update"])
            .unwrap();
        assert!(m.get_flag("update"));
    }

    #[test]
    fn consumer_positional_composes_with_the_standard_surface() {
        // A consumer's own positional arg coexists with the update verb/flag.
        let cmd = tachyon_cli()
            .command()
            .arg(Arg::new("file").index(1).value_name("FILE"));
        let m = cmd.try_get_matches_from(["tachyon", "notes.md"]).unwrap();
        assert_eq!(m.subcommand_name(), None);
        assert_eq!(
            m.get_one::<String>("file").map(String::as_str),
            Some("notes.md")
        );
    }

    #[test]
    fn dispatch_passes_through_a_consumer_positional() {
        let cli = tachyon_cli();
        let cmd = cli
            .command()
            .arg(Arg::new("file").index(1).value_name("FILE"));
        let m = cmd.try_get_matches_from(["tachyon", "notes.md"]).unwrap();
        let outcome = cli.dispatch(&m, &UpdateConfig::default()).unwrap();
        assert_eq!(outcome, Outcome::Passthrough);
    }

    #[test]
    fn dispatch_version_verb_is_handled() {
        let cli = Cli::new("tachyon")
            .version("0.1.0")
            .version_surface(Surface::Both);
        let m = cli
            .command()
            .try_get_matches_from(["tachyon", "version"])
            .unwrap();
        assert_eq!(
            cli.dispatch(&m, &UpdateConfig::default()).unwrap(),
            Outcome::Handled
        );
    }

    #[test]
    fn dispatch_update_without_a_source_errors_before_installing() {
        // Safe to exercise the update dispatch path: run() resolves the source
        // first, so a default (empty) config errors at NoSource *before* any
        // `cargo install` is ever spawned.
        let cli = tachyon_cli();
        let m = cli
            .command()
            .try_get_matches_from(["tachyon", "update"])
            .unwrap();
        let err = cli.dispatch(&m, &UpdateConfig::default()).unwrap_err();
        assert!(matches!(err, UpdateError::NoSource));
    }

    #[test]
    fn version_flag_off_removes_it() {
        // With version as a Verb only, `--version` must not be accepted.
        let cli = Cli::new("app")
            .version("1.0.0")
            .version_surface(Surface::Verb);
        let err = cli
            .command()
            .try_get_matches_from(["app", "--version"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::UnknownArgument);
    }

    #[test]
    fn version_flag_on_is_reported_by_clap() {
        // With version as a Flag, clap intercepts `--version` at parse time.
        let cli = Cli::new("app")
            .version("1.0.0")
            .version_surface(Surface::Flag);
        let err = cli
            .command()
            .try_get_matches_from(["app", "--version"])
            .unwrap_err();
        assert_eq!(err.kind(), clap::error::ErrorKind::DisplayVersion);
    }
}
