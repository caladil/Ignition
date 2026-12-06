//! The run script: a header that imports `Ignition.Hooks`, the host's own
//! library if it has one, then the hook.

use std::path::{Path, PathBuf};

use crate::INPUT_ENV;
use crate::launch::EXIT_NO_MODULE;
use crate::module::{MODULE_NAME, MODULE_VERSION};

/// Where the run script imports `Ignition.Hooks` from.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Module {
    /// From PowerShell's module path, at this version or later: the module a
    /// machine has installed.
    Installed {
        /// The oldest version the run accepts.
        min_version: String,
    },
    /// From this manifest (`Ignition.Hooks.psd1`) exactly.
    Path(PathBuf),
}

impl Module {
    /// The installed module, at this crate's version or later.
    #[must_use]
    pub fn installed() -> Self {
        Self::Installed {
            min_version: MODULE_VERSION.into(),
        }
    }

    /// The copy [`crate::install_module`] writes under `root`, by its
    /// manifest: `<root>/Ignition.Hooks/<version>/Ignition.Hooks.psd1`. For a
    /// host that installs this crate's own copy where only its runs import it
    /// (a run's folder), so a run never meets a missing or stale module.
    #[must_use]
    pub fn at(root: &Path) -> Self {
        Self::Path(
            root.join(MODULE_NAME)
                .join(MODULE_VERSION)
                .join(format!("{MODULE_NAME}.psd1")),
        )
    }

    /// This crate's own copy of the module, in its source: what its tests and
    /// a consumer's conformance tests import, needing nothing installed.
    #[must_use]
    pub fn bundled() -> Self {
        Self::Path(
            PathBuf::from(env!("CARGO_MANIFEST_DIR"))
                .join("powershell")
                .join(MODULE_NAME)
                .join(format!("{MODULE_NAME}.psd1")),
        )
    }
}

/// The hook itself.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Body {
    /// The script's text, written into the run script after the header: a
    /// hook the host ships.
    Inline(String),
    /// A script run in place, dot-sourced, so it starts beside its neighbours
    /// and can reach them by relative path: a project's own hook. Its exit
    /// code, a `Stop-Hook`'s included, is carried out as the run's.
    DotSource(PathBuf),
}

/// A PowerShell single-quoted string holding exactly `value`. PowerShell takes
/// the typographic single quotes as quotes too, so each is doubled as `'` is.
pub(crate) fn single_quoted(value: &str) -> String {
    let mut out = String::with_capacity(value.len() + 2);
    out.push('\'');
    for c in value.chars() {
        if matches!(c, '\'' | '\u{2018}' | '\u{2019}' | '\u{201a}' | '\u{201b}') {
            out.push(c);
        }
        out.push(c);
    }
    out.push('\'');
    out
}

/// Everything a run script holds: the module it imports, the host's own
/// library, what to do when the module won't load, and the hook.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Script {
    /// Where the module is imported from.
    pub module: Module,
    /// The host's own PowerShell, run after the module is imported and before
    /// the hook: functions of its own (wrappers over the host's tools) every
    /// hook it runs can call. Neither the crate nor the module reads it.
    pub library: Option<String>,
    /// What the person does when the module won't load, in the host's words:
    /// one or more sentences added after why, in the output and the result.
    pub remedy: Option<String>,
    /// The hook.
    pub body: Body,
}

impl Script {
    /// The module and the hook, with no library and no remedy.
    #[must_use]
    pub fn new(module: Module, body: Body) -> Self {
        Self {
            module,
            library: None,
            remedy: None,
            body,
        }
    }

    /// The run script's text: stop on any error, import the module (a run
    /// whose module won't load says so, and the remedy, in its result and
    /// exits [`EXIT_NO_MODULE`], running nothing), then the library, then the
    /// hook.
    #[must_use]
    pub fn compose(&self) -> String {
        compose_parts(
            &self.module,
            self.library.as_deref(),
            self.remedy.as_deref(),
            &self.body,
        )
    }
}

/// The run script for `module` and `body` alone ([`Script::compose`] with no
/// library and no remedy).
#[must_use]
pub fn compose(module: &Module, body: &Body) -> String {
    compose_parts(module, None, None, body)
}

fn compose_parts(
    module: &Module,
    library: Option<&str>,
    remedy: Option<&str>,
    body: &Body,
) -> String {
    let (import, wanted) = match module {
        Module::Installed { min_version } => (
            format!(
                "Import-Module -Name {} -MinimumVersion {} -ErrorAction Stop",
                single_quoted(MODULE_NAME),
                single_quoted(min_version)
            ),
            format!("{MODULE_NAME} {min_version} or later"),
        ),
        Module::Path(p) => {
            let shown = p.display().to_string();
            (
                format!(
                    "Import-Module -Name {} -ErrorAction Stop",
                    single_quoted(&shown)
                ),
                format!("{MODULE_NAME} from {shown}"),
            )
        }
    };
    let wanted = single_quoted(&wanted);
    // The host's remedy follows why, in the same run of sentences.
    let remedy = remedy
        .map(str::trim)
        .filter(|r| !r.is_empty())
        .map(|r| format!("    $why = \"$why $({})\"\n", single_quoted(r)))
        .unwrap_or_default();
    let mut text = format!(
        "# A hook's run script, written by a hook runner (ignition-hook {MODULE_VERSION}):\n\
         # the module, the host's library if any, then the hook.\n\
         $ErrorActionPreference = 'Stop'\n\
         try {{\n    {import}\n}} catch {{\n    \
         $why = \"The hook couldn't load the PowerShell module $({wanted}): $($_.Exception.Message) Nothing ran.\"\n\
         {remedy}    \
         [Console]::Error.WriteLine($why)\n    \
         if ($env:{INPUT_ENV}) {{\n        \
         try {{\n            \
         $result = (Get-Content -LiteralPath $env:{INPUT_ENV} -Raw | ConvertFrom-Json).result\n            \
         @{{ text = $why }} | ConvertTo-Json -Compress | Set-Content -LiteralPath $result -Encoding utf8NoBOM\n        \
         }} catch {{ }}\n    }}\n    \
         exit {EXIT_NO_MODULE}\n}}\n\n"
    );
    if let Some(lib) = library.filter(|l| !l.trim().is_empty()) {
        text.push_str(
            "# --- the host's library -----------------------------------------------------\n",
        );
        text.push_str(lib);
        if !lib.ends_with('\n') {
            text.push('\n');
        }
        text.push('\n');
    }
    text.push_str(
        "# --- the hook ---------------------------------------------------------------\n",
    );
    match body {
        Body::Inline(script) => {
            text.push_str(script);
            if !script.ends_with('\n') {
                text.push('\n');
            }
        }
        Body::DotSource(path) => {
            text.push_str(&format!(
                "$global:LASTEXITCODE = 0\n. {}\nexit $LASTEXITCODE\n",
                single_quoted(&path.display().to_string())
            ));
        }
    }
    text
}
