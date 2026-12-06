//! The PowerShell module `Ignition.Hooks`, carried inside the crate so a host
//! can install the exact copy its runner was built with.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use crate::HookError;

/// The module's name, as `Import-Module` takes it.
pub const MODULE_NAME: &str = "Ignition.Hooks";

/// The module's version: the workspace's, which its manifest must carry.
pub const MODULE_VERSION: &str = env!("CARGO_PKG_VERSION");

/// The module's manifest, `Ignition.Hooks.psd1`.
pub const MODULE_MANIFEST: &str = include_str!("../powershell/Ignition.Hooks/Ignition.Hooks.psd1");

/// The module's script, `Ignition.Hooks.psm1`.
pub const MODULE_SCRIPT: &str = include_str!("../powershell/Ignition.Hooks/Ignition.Hooks.psm1");

/// Install the module under a module folder `root` (one on PowerShell's
/// `PSModulePath`), in PowerShell's versioned layout,
/// `<root>/Ignition.Hooks/<version>/`, replacing whatever that version's
/// folder held. Returns that folder. Other versions are left alone.
///
/// # Errors
/// The folder couldn't be emptied or written.
pub fn install_module(root: &Path) -> Result<PathBuf, HookError> {
    let at = root.join(MODULE_NAME).join(MODULE_VERSION);
    if at.exists() {
        std::fs::remove_dir_all(&at)
            .map_err(|e| HookError::io(format!("empty {}", at.display()), e))?;
    }
    std::fs::create_dir_all(&at).map_err(|e| HookError::io(format!("make {}", at.display()), e))?;
    for (name, text) in [
        (format!("{MODULE_NAME}.psd1"), MODULE_MANIFEST),
        (format!("{MODULE_NAME}.psm1"), MODULE_SCRIPT),
    ] {
        let file = at.join(name);
        std::fs::write(&file, text)
            .map_err(|e| HookError::io(format!("write {}", file.display()), e))?;
    }
    Ok(at)
}

/// The current user's own module folder, as `pwsh` itself places it: the
/// Documents folder's `PowerShell/Modules` on Windows (wherever Documents has
/// been moved to), `$XDG_DATA_HOME/powershell/Modules` or
/// `~/.local/share/powershell/Modules` elsewhere.
///
/// # Errors
/// `pwsh` couldn't be started, or answered with something that isn't an
/// absolute path.
pub fn user_module_root(pwsh: &Path) -> Result<PathBuf, HookError> {
    const ASK: &str = "if ($IsWindows) { Join-Path ([Environment]::GetFolderPath('MyDocuments')) 'PowerShell/Modules' } \
                       else { $data = if ($env:XDG_DATA_HOME) { $env:XDG_DATA_HOME } else { Join-Path $HOME '.local/share' }; Join-Path $data 'powershell/Modules' }";
    let out = Command::new(pwsh)
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command", ASK])
        .stdin(Stdio::null())
        .output()
        .map_err(|source| HookError::NoPwsh {
            pwsh: pwsh.display().to_string(),
            source,
        })?;
    let answer = String::from_utf8_lossy(&out.stdout).trim().to_string();
    let path = PathBuf::from(&answer);
    if !out.status.success() || answer.is_empty() || !path.is_absolute() {
        return Err(HookError::Invalid(format!(
            "PowerShell didn't say where the user's modules go (exit {:?}): {answer:?} {}",
            out.status.code(),
            String::from_utf8_lossy(&out.stderr).trim()
        )));
    }
    // Join-Path keeps the forward slash it was given on Windows; the path is
    // the same either way, but compared as components.
    Ok(path.components().collect())
}
