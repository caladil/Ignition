//! Self-update subsystem — see `docs/ADR-002`.
//!
//! Reinstall a consumer's binaries from a configured source: a local workspace
//! checkout (`cargo install --path <root>/cmd/<name>`) or the latest release
//! tag of a remote git repo (`cargo install --git <url> --tag`). Ported and
//! generalized from Athena's `athena update` engine.
//!
//! The library owns the *how* — source resolution, tag discovery, cargo-bin-dir
//! resolution, Windows self-replacement, running `cargo install`. The consumer
//! owns the *what* — [`which binaries`](Binary) to install and each one's extra
//! `cargo install` arguments (e.g. `--features desktop` for a Tauri shell), and
//! the [`UpdateConfig`] source (typically embedded in its config schema, like
//! [`crate::logging::LogConfig`]).
//!
//! # Windows self-replacement
//!
//! `cargo install` replaces the target by moving a freshly built binary over
//! it, which Windows forbids while that binary is running (`Access is denied`,
//! os error 5) — and self-update updates the very binary that may be running.
//! Windows *does* allow *renaming* a running executable, so [`run`] renames the
//! destination aside (`<name>.exe.old`) before each install; `cargo` then places
//! the new binary where nothing exists, and the running process keeps executing
//! from the renamed file until it exits. Unix can overwrite a running binary
//! outright, so there it is a no-op.

use std::path::{Path, PathBuf};
use std::process::Command;

use serde::{Deserialize, Serialize};

/// A binary to (re)install, with the extra `cargo install` arguments it needs.
///
/// The name doubles as the workspace path segment for a local install
/// (`<root>/cmd/<name>`) and the binary name for a remote install. `extra_args`
/// carries anything else the install needs — most often `--features <feat>` for
/// a binary whose real entry point is behind a Cargo feature.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Binary {
    /// The binary / `cmd/<name>` directory name.
    pub name: String,
    /// Extra arguments appended to `cargo install` (e.g. `["--features",
    /// "desktop"]`).
    pub extra_args: Vec<String>,
}

impl Binary {
    /// A binary installed with no extra arguments.
    pub fn new(name: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            extra_args: Vec::new(),
        }
    }

    /// A binary whose real entry point is behind a Cargo `feature` — installed
    /// with `--features <feature>` (the common case for a Tauri desktop shell).
    pub fn with_feature(name: impl Into<String>, feature: impl Into<String>) -> Self {
        Self {
            name: name.into(),
            extra_args: vec!["--features".to_string(), feature.into()],
        }
    }

    /// A binary with an arbitrary set of extra `cargo install` arguments.
    pub fn with_args<I, S>(name: impl Into<String>, args: I) -> Self
    where
        I: IntoIterator<Item = S>,
        S: Into<String>,
    {
        Self {
            name: name.into(),
            extra_args: args.into_iter().map(Into::into).collect(),
        }
    }
}

/// The update source, typically the `[update]` table of a consumer's config.
///
/// Ignition-owned schema — unlike a consumer's own config, the update *source*
/// is Ignition's mechanic, so every tool spells it the same way. Embed it in a
/// consumer schema exactly like [`crate::logging::LogConfig`]:
///
/// ```
/// # use serde::{Deserialize, Serialize};
/// #[derive(Serialize, Deserialize, Default)]
/// struct MyConfig {
///     #[serde(default)]
///     update: ignition::update::UpdateConfig,
/// }
/// ```
///
/// A local checkout takes precedence over a remote when both are set.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct UpdateConfig {
    /// A local workspace checkout to `cargo install --path` from.
    #[serde(default)]
    pub local_repo: Option<PathBuf>,
    /// A git URL to `cargo install --git` the latest release tag from, when no
    /// `local_repo` is set.
    #[serde(default)]
    pub remote: Option<String>,
}

/// Errors the update subsystem can surface.
#[derive(Debug, thiserror::Error)]
pub enum UpdateError {
    /// Neither `local_repo` nor `remote` is configured.
    #[error(
        "no update source configured; set `[update].local_repo` (a local checkout) or \
         `[update].remote` (a git URL)"
    )]
    NoSource,
    /// `local_repo` is set but does not look like a workspace checkout of the
    /// requested binaries (no `cmd/<name>` directory).
    #[error("{path} is not a workspace checkout (no cmd/{name} directory)")]
    NotAWorkspace {
        /// The configured `local_repo` path.
        path: PathBuf,
        /// The binary whose `cmd/<name>` directory was missing.
        name: String,
    },
    /// A remote was listed but advertises no `vMAJOR.MINOR.PATCH` release tags.
    #[error("`{remote}` has no vMAJOR.MINOR.PATCH release tags to update to")]
    NoTags {
        /// The configured remote URL.
        remote: String,
    },
    /// No binaries were supplied to install.
    #[error("no binaries to install")]
    NoBinaries,
    /// The cargo bin directory could not be located.
    #[error("could not locate the cargo bin directory (set CARGO_HOME or CARGO_INSTALL_ROOT)")]
    NoCargoBinDir,
    /// A `git`/`cargo` process could not be launched, or a destination binary
    /// could not be renamed aside.
    #[error("{context}")]
    Io {
        /// What was being attempted.
        context: String,
        /// The underlying I/O error.
        #[source]
        source: std::io::Error,
    },
    /// A `cargo install` exited non-zero.
    #[error("`cargo install` failed for `{binary}` (exit {code})")]
    Install {
        /// The binary whose install failed.
        binary: String,
        /// The process exit code (or `-1` if it was killed by a signal).
        code: i32,
    },
    /// `git ls-remote` failed for the configured remote.
    #[error("could not list tags from `{remote}`: {message}")]
    Remote {
        /// The configured remote URL.
        remote: String,
        /// The captured `git` stderr.
        message: String,
    },
}

/// What a completed [`run`] installed.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateReport {
    /// A human-readable description of the source installed from.
    pub source: String,
    /// The names of the binaries installed.
    pub binaries: Vec<String>,
}

/// The result of a [`check`]: the running version, the newest available version
/// (if a source is configured and reachable), and whether it is newer.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct UpdateCheck {
    /// The currently running version, e.g. `0.1.0`.
    pub current: String,
    /// The newest version the configured source offers, if any.
    pub latest: Option<String>,
    /// Whether `latest` is strictly newer than `current`.
    pub available: bool,
}

/// Reinstall `binaries` from the source in `config`.
///
/// A local checkout is preferred when both are set. Each binary is installed
/// with `cargo install --force <source-args> <extra_args>`.
///
/// # Errors
///
/// [`UpdateError::NoBinaries`] if `binaries` is empty; [`UpdateError::NoSource`]
/// if nothing is configured; [`UpdateError::NotAWorkspace`] if `local_repo` is
/// not a checkout of the binaries; [`UpdateError::NoTags`]/[`UpdateError::Remote`]
/// for remote resolution failures; [`UpdateError::Install`] if a `cargo install`
/// fails; [`UpdateError::Io`]/[`UpdateError::NoCargoBinDir`] for process or path
/// failures.
pub fn run(config: &UpdateConfig, binaries: &[Binary]) -> Result<UpdateReport, UpdateError> {
    if binaries.is_empty() {
        return Err(UpdateError::NoBinaries);
    }
    let source = resolve_source(config, binaries)?;
    let bin_dir = cargo_bin_dir()?;

    for bin in binaries {
        prepare_dest(&bin_dir, &bin.name)?;
        let mut args: Vec<String> = vec!["install".into(), "--force".into()];
        match &source {
            Source::Local(root) => {
                args.push("--path".into());
                args.push(root.join("cmd").join(&bin.name).display().to_string());
            }
            Source::Remote { url, tag } => {
                args.push("--git".into());
                args.push(url.clone());
                args.push("--tag".into());
                args.push(tag.clone());
                args.push(bin.name.clone());
            }
        }
        args.extend(bin.extra_args.iter().cloned());
        run_cargo_install(&args, &bin.name)?;
    }

    Ok(UpdateReport {
        source: source.label(),
        binaries: binaries.iter().map(|b| b.name.clone()).collect(),
    })
}

/// Check the configured source for a newer version without installing anything.
///
/// `current` is the caller's own version (e.g. `env!("CARGO_PKG_VERSION")`). An
/// unconfigured or unreachable source is not an error — it yields
/// `latest: None, available: false` — so a GUI can call this unconditionally at
/// startup.
#[must_use]
pub fn check(config: &UpdateConfig, current: &str) -> UpdateCheck {
    let latest = latest_available(config);
    let available = match (
        parse_version(current),
        latest.as_deref().and_then(parse_version),
    ) {
        (Some(cur), Some(new)) => new > cur,
        _ => false,
    };
    UpdateCheck {
        current: current.to_string(),
        latest,
        available,
    }
}

/// Where an update is installed from.
#[derive(Debug)]
enum Source {
    Local(PathBuf),
    Remote { url: String, tag: String },
}

impl Source {
    fn label(&self) -> String {
        match self {
            Self::Local(path) => format!("local checkout {}", path.display()),
            Self::Remote { url, tag } => format!("{url} @ {tag}"),
        }
    }
}

/// Resolve the install source, preferring a local checkout.
fn resolve_source(config: &UpdateConfig, binaries: &[Binary]) -> Result<Source, UpdateError> {
    if let Some(local) = &config.local_repo {
        // Validate against the first binary: a checkout that has this binary's
        // `cmd/<name>` is the right workspace; `cargo install` surfaces any
        // per-binary path problem beyond that.
        let first = &binaries[0].name;
        if !local.join("cmd").join(first).is_dir() {
            return Err(UpdateError::NotAWorkspace {
                path: local.clone(),
                name: first.clone(),
            });
        }
        return Ok(Source::Local(local.clone()));
    }
    if let Some(remote) = &config.remote {
        let tag = latest_remote_tag(remote)?;
        return Ok(Source::Remote {
            url: remote.clone(),
            tag,
        });
    }
    Err(UpdateError::NoSource)
}

/// The newest version the configured source advertises, or `None` if none is
/// configured or it cannot be read.
fn latest_available(config: &UpdateConfig) -> Option<String> {
    if let Some(local) = &config.local_repo {
        return local_repo_version(local);
    }
    if let Some(remote) = &config.remote {
        return latest_remote_tag(remote).ok();
    }
    None
}

/// The highest `vMAJOR.MINOR.PATCH` tag advertised by `remote`, via
/// `git ls-remote --tags --refs` (`--refs` drops the `^{}` annotated-tag peels).
fn latest_remote_tag(remote: &str) -> Result<String, UpdateError> {
    let out = Command::new("git")
        .args(["ls-remote", "--tags", "--refs", remote])
        .output()
        .map_err(|source| UpdateError::Io {
            context: format!("could not run `git ls-remote {remote}`"),
            source,
        })?;
    if !out.status.success() {
        return Err(UpdateError::Remote {
            remote: remote.to_string(),
            message: String::from_utf8_lossy(&out.stderr).trim().to_string(),
        });
    }
    String::from_utf8_lossy(&out.stdout)
        .lines()
        .filter_map(|line| line.rsplit('/').next())
        .filter(|tag| parse_version(tag).is_some())
        .max_by_key(|tag| parse_version(tag).unwrap_or((0, 0, 0)))
        .map(ToString::to_string)
        .ok_or_else(|| UpdateError::NoTags {
            remote: remote.to_string(),
        })
}

/// The version of a local checkout's `Cargo.toml`, as `vMAJOR.MINOR.PATCH`
/// (prefixed to match remote tags). Handles both a workspace
/// (`[workspace.package].version`) and a single crate (`[package].version`);
/// `None` if it cannot be read.
fn local_repo_version(local: &Path) -> Option<String> {
    let text = std::fs::read_to_string(local.join("Cargo.toml")).ok()?;
    let value: toml_edit::DocumentMut = text.parse().ok()?;
    let raw = value
        .get("workspace")
        .and_then(|w| w.get("package"))
        .and_then(|p| p.get("version"))
        .or_else(|| value.get("package").and_then(|p| p.get("version")))?
        .as_str()?;
    Some(format!("v{raw}"))
}

/// Parse a `vMAJOR.MINOR.PATCH` (or bare `MAJOR.MINOR.PATCH`) string into a
/// comparable tuple. Rejects anything with a pre-release/extra component so only
/// clean release versions ever compare.
fn parse_version(tag: &str) -> Option<(u64, u64, u64)> {
    let mut parts = tag.strip_prefix('v').unwrap_or(tag).split('.');
    let major = parts.next()?.parse().ok()?;
    let minor = parts.next()?.parse().ok()?;
    let patch = parts.next()?.parse().ok()?;
    if parts.next().is_some() {
        return None;
    }
    Some((major, minor, patch))
}

/// The cargo bin directory (`$CARGO_INSTALL_ROOT/bin`, else `$CARGO_HOME/bin`,
/// else `~/.cargo/bin`).
fn cargo_bin_dir() -> Result<PathBuf, UpdateError> {
    if let Some(root) = std::env::var_os("CARGO_INSTALL_ROOT") {
        return Ok(PathBuf::from(root).join("bin"));
    }
    if let Some(home) = std::env::var_os("CARGO_HOME") {
        return Ok(PathBuf::from(home).join("bin"));
    }
    dirs::home_dir()
        .map(|h| h.join(".cargo").join("bin"))
        .ok_or(UpdateError::NoCargoBinDir)
}

/// Rename `<bin_dir>/<name>.exe` aside on Windows so `cargo install` can place
/// the new binary even when the old one is running (see the module docs).
#[cfg(windows)]
fn prepare_dest(bin_dir: &Path, name: &str) -> Result<(), UpdateError> {
    let exe = bin_dir.join(format!("{name}.exe"));
    let old = bin_dir.join(format!("{name}.exe.old"));
    // Best-effort: a `.old` from a prior update may still be locked by a process
    // still running; leaving it is harmless.
    let _ = std::fs::remove_file(&old);
    if exe.exists() {
        std::fs::rename(&exe, &old).map_err(|source| UpdateError::Io {
            context: format!("could not rename {} aside", exe.display()),
            source,
        })?;
    }
    Ok(())
}

/// Unix can overwrite a running binary, so nothing to prepare.
#[cfg(not(windows))]
#[allow(clippy::unnecessary_wraps)]
fn prepare_dest(_bin_dir: &Path, _name: &str) -> Result<(), UpdateError> {
    Ok(())
}

/// Run `cargo install` with `args`, inheriting stdio so the caller's terminal
/// shows the build progress (an install takes tens of seconds).
fn run_cargo_install(args: &[String], name: &str) -> Result<(), UpdateError> {
    let status = Command::new("cargo")
        .args(args)
        .status()
        .map_err(|source| UpdateError::Io {
            context: "could not run `cargo`. Is Rust/cargo installed and on PATH?".to_string(),
            source,
        })?;
    if !status.success() {
        return Err(UpdateError::Install {
            binary: name.to_string(),
            code: status.code().unwrap_or(-1),
        });
    }
    Ok(())
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

    #[test]
    fn parse_version_accepts_v_prefixed_and_bare() {
        assert_eq!(parse_version("v0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_version("0.1.0"), Some((0, 1, 0)));
        assert_eq!(parse_version("v10.20.30"), Some((10, 20, 30)));
    }

    #[test]
    fn parse_version_rejects_prerelease_and_junk() {
        assert_eq!(parse_version("v0.1.0-rc1"), None);
        assert_eq!(parse_version("v1.2.3.4"), None);
        assert_eq!(parse_version("nightly"), None);
        assert_eq!(parse_version("v1.2"), None);
    }

    #[test]
    fn newer_version_compares_greater() {
        assert!(parse_version("v0.2.0") > parse_version("v0.1.9"));
        assert!(parse_version("v1.0.0") > parse_version("v0.99.99"));
    }

    #[test]
    fn resolve_source_errors_when_nothing_configured() {
        let err = resolve_source(&UpdateConfig::default(), &[Binary::new("x")]).unwrap_err();
        assert!(matches!(err, UpdateError::NoSource));
    }

    #[test]
    fn run_errors_with_no_binaries() {
        let err = run(&UpdateConfig::default(), &[]).unwrap_err();
        assert!(matches!(err, UpdateError::NoBinaries));
    }

    #[test]
    fn resolve_source_rejects_a_local_repo_that_is_not_a_workspace() {
        let dir = tempfile::tempdir().unwrap();
        let config = UpdateConfig {
            local_repo: Some(dir.path().to_path_buf()),
            ..UpdateConfig::default()
        };
        let err = resolve_source(&config, &[Binary::new("tachyon")]).unwrap_err();
        assert!(matches!(err, UpdateError::NotAWorkspace { .. }));
    }

    #[test]
    fn resolve_source_accepts_a_workspace_checkout_of_the_binary() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::create_dir_all(dir.path().join("cmd/tachyon")).unwrap();
        let config = UpdateConfig {
            local_repo: Some(dir.path().to_path_buf()),
            ..UpdateConfig::default()
        };
        let src = resolve_source(&config, &[Binary::new("tachyon")]).unwrap();
        assert!(matches!(src, Source::Local(_)));
    }

    #[test]
    fn check_reports_available_when_local_workspace_is_newer() {
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[workspace.package]\nversion = \"0.9.0\"\n",
        )
        .unwrap();
        let config = UpdateConfig {
            local_repo: Some(dir.path().to_path_buf()),
            ..UpdateConfig::default()
        };
        let check = check(&config, "0.1.0");
        assert_eq!(check.latest.as_deref(), Some("v0.9.0"));
        assert!(check.available);
    }

    #[test]
    fn check_reads_a_single_crate_package_version() {
        // Not every consumer is a workspace: a plain `[package].version` (like
        // Ignition's own Cargo.toml) must resolve too.
        let dir = tempfile::tempdir().unwrap();
        std::fs::write(
            dir.path().join("Cargo.toml"),
            "[package]\nname = \"solo\"\nversion = \"2.3.4\"\n",
        )
        .unwrap();
        let config = UpdateConfig {
            local_repo: Some(dir.path().to_path_buf()),
            ..UpdateConfig::default()
        };
        assert_eq!(check(&config, "0.1.0").latest.as_deref(), Some("v2.3.4"));
    }

    #[test]
    fn check_reports_none_when_no_source_configured() {
        let check = check(&UpdateConfig::default(), "0.1.0");
        assert_eq!(check.latest, None);
        assert!(!check.available);
    }

    #[test]
    fn binary_constructors_build_expected_args() {
        assert_eq!(Binary::new("a").extra_args, Vec::<String>::new());
        assert_eq!(
            Binary::with_feature("a", "desktop").extra_args,
            vec!["--features".to_string(), "desktop".to_string()]
        );
        assert_eq!(
            Binary::with_args("a", ["--locked", "--profile", "release"]).extra_args,
            vec![
                "--locked".to_string(),
                "--profile".to_string(),
                "release".to_string()
            ]
        );
    }
}
