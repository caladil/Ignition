//! Launching the run script with PowerShell 7, out of process.

use std::ffi::OsString;
use std::io::Write as _;
use std::path::{Path, PathBuf};
use std::process::{Command, ExitStatus, Stdio};

use crate::HookError;
use crate::folder::{Run, RunFolder};
use crate::input::{INPUT_ENV, LegacyEnv};

/// The exit code of a run the runner refused before the hook started (its
/// folder unreadable, its starting folder missing).
pub const EXIT_REFUSED: i32 = 1;

/// The exit code of a run whose module wouldn't load: the hook didn't run.
pub const EXIT_NO_MODULE: i32 = 126;

/// The exit code of a run whose PowerShell couldn't be started.
pub const EXIT_NO_PWSH: i32 = 127;

/// Where a run's output goes.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Output {
    /// The runner's own standard output and error: a terminal the person
    /// watches.
    Inherit,
    /// Appended, both streams, to the folder's `output.log`, for a window that
    /// shows it as it grows.
    Log,
    /// Caught and handed back in [`Ran`].
    Capture,
    /// Dropped.
    Discard,
}

type Configure = Box<dyn Fn(&mut Command) + Send + Sync>;

/// What a run's standard input is.
#[derive(Clone, PartialEq, Eq)]
enum Stdin {
    /// Empty: the script reads nothing.
    Empty,
    /// These bytes, written and then closed.
    Bytes(Wiped),
    /// The runner's own, for a hook a person types into in a terminal.
    Inherit,
}

/// Bytes overwritten with zeros when dropped: a host hands a run its secrets
/// on standard input, and no copy the runner made should outlive it.
#[derive(Clone, PartialEq, Eq)]
struct Wiped(Vec<u8>);

impl Drop for Wiped {
    fn drop(&mut self) {
        // The crate forbids `unsafe`, so no volatile write: each zero is
        // handed to `black_box`, which the optimiser must treat as read, so
        // the writes aren't dropped as dead. Best effort, as any wipe in safe
        // Rust is.
        for b in &mut self.0 {
            *b = 0;
            std::hint::black_box(&*b);
        }
        std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    }
}

/// How to launch a run. Built with its methods, from [`Launch::new`].
pub struct Launch {
    pwsh: PathBuf,
    output: Output,
    legacy: Option<LegacyEnv>,
    env: Vec<(OsString, OsString)>,
    stdin: Stdin,
    configure: Option<Configure>,
}

impl std::fmt::Debug for Launch {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        // The extra variables and standard input may carry secrets: shown by
        // name and size only.
        f.debug_struct("Launch")
            .field("pwsh", &self.pwsh)
            .field("output", &self.output)
            .field("legacy", &self.legacy)
            .field("env", &self.env.iter().map(|(k, _)| k).collect::<Vec<_>>())
            .field(
                "stdin",
                &match &self.stdin {
                    Stdin::Empty => "empty".to_string(),
                    Stdin::Bytes(b) => format!("{} bytes", b.0.len()),
                    Stdin::Inherit => "inherited".to_string(),
                },
            )
            .field("configure", &self.configure.is_some())
            .finish()
    }
}

impl Default for Launch {
    fn default() -> Self {
        Self::new()
    }
}

impl Launch {
    /// `pwsh` from the PATH, output inherited, standard input empty, no
    /// legacy variables, nothing extra.
    #[must_use]
    pub fn new() -> Self {
        Self {
            pwsh: PathBuf::from("pwsh"),
            output: Output::Inherit,
            legacy: None,
            env: Vec::new(),
            stdin: Stdin::Empty,
            configure: None,
        }
    }

    /// The PowerShell 7 to run: a name on the PATH or a path.
    #[must_use]
    pub fn pwsh(mut self, pwsh: impl Into<PathBuf>) -> Self {
        self.pwsh = pwsh.into();
        self
    }

    /// Where the output goes.
    #[must_use]
    pub fn output(mut self, output: Output) -> Self {
        self.output = output;
        self
    }

    /// Also set the old variables, under `prefix` ([`LegacyEnv`]).
    ///
    /// # Errors
    /// The prefix isn't one [`LegacyEnv::new`] takes.
    pub fn legacy_env(mut self, prefix: &str) -> Result<Self, HookError> {
        self.legacy = Some(LegacyEnv::new(prefix)?);
        Ok(self)
    }

    /// One more variable for the run, set before the run's own, so a name the
    /// run sets (the input's, the legacy ones) wins.
    #[must_use]
    pub fn env(mut self, key: impl Into<OsString>, value: impl Into<OsString>) -> Self {
        self.env.push((key.into(), value.into()));
        self
    }

    /// Bytes for the script's standard input, written and then closed, and
    /// every copy the runner holds overwritten with zeros once it is done
    /// with them (a host's secrets travel this way). Without them (or
    /// [`Launch::inherit_stdin`]) its standard input is empty. The last of the
    /// two called wins.
    #[must_use]
    pub fn stdin(mut self, bytes: Vec<u8>) -> Self {
        self.stdin = Stdin::Bytes(Wiped(bytes));
        self
    }

    /// The runner's own standard input for the script: for a hook a person
    /// types into, in the terminal the runner shows. The last of this and
    /// [`Launch::stdin`] called wins.
    #[must_use]
    pub fn inherit_stdin(mut self) -> Self {
        self.stdin = Stdin::Inherit;
        self
    }

    /// The host's last word on the command before it starts: a creation flag
    /// for no console window, a variable of its own.
    #[must_use]
    pub fn configure(mut self, f: impl Fn(&mut Command) + Send + Sync + 'static) -> Self {
        self.configure = Some(Box::new(f));
        self
    }
}

/// How a run went.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Ran {
    /// The script's exit code. On Unix, a run ended by a signal is 128 plus
    /// the signal's number, as a shell reports it.
    pub exit: i32,
    /// Its standard output, with [`Output::Capture`].
    pub stdout: Option<String>,
    /// Its standard error, with [`Output::Capture`].
    pub stderr: Option<String>,
}

/// Run the script of a run already read from `folder`: `pwsh -NoLogo
/// -NoProfile -NonInteractive -File <script>`, starting in the input's folder
/// (or the run folder), with [`INPUT_ENV`] set, then the legacy variables if
/// asked for. Waits for it to end. Writes no `exit.json`: the host does,
/// after anything of its own.
///
/// # Errors
/// [`HookError::Invalid`]: the input's folder doesn't exist.
/// [`HookError::NoPwsh`]: PowerShell couldn't be started.
/// [`HookError::Io`]: the log couldn't be opened.
pub fn run(folder: &RunFolder, run: &Run, launch: &Launch) -> Result<Ran, HookError> {
    let start_in = match &run.input.folder {
        Some(f) if Path::new(f).is_dir() => PathBuf::from(f),
        Some(f) => {
            return Err(HookError::Invalid(format!(
                "The hook starts in {f}, which isn't a folder on this computer."
            )));
        }
        None => folder.path().to_path_buf(),
    };
    let mut cmd = Command::new(&launch.pwsh);
    cmd.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(run.script_path(folder))
        .current_dir(start_in);
    for (k, v) in &launch.env {
        cmd.env(k, v);
    }
    cmd.env(INPUT_ENV, folder.input_path());
    if let Some(legacy) = &launch.legacy {
        let args = legacy.arg_prefix();
        for (k, _) in std::env::vars_os() {
            if k.to_str().is_some_and(|k| k.starts_with(&args)) {
                cmd.env_remove(k);
            }
        }
        for (k, _) in &launch.env {
            if k.to_str().is_some_and(|k| k.starts_with(&args)) {
                cmd.env_remove(k);
            }
        }
        for k in legacy.unset(&run.input) {
            cmd.env_remove(k);
        }
        for (k, v) in legacy.vars(&run.input) {
            cmd.env(k, v);
        }
    }
    cmd.stdin(match launch.stdin {
        Stdin::Empty => Stdio::null(),
        Stdin::Bytes(_) => Stdio::piped(),
        Stdin::Inherit => Stdio::inherit(),
    });
    match launch.output {
        Output::Inherit => {
            cmd.stdout(Stdio::inherit()).stderr(Stdio::inherit());
        }
        Output::Log => {
            let open = || {
                std::fs::OpenOptions::new()
                    .create(true)
                    .append(true)
                    .open(folder.output_path())
                    .map_err(|e| HookError::io("open the run's log", e))
            };
            cmd.stdout(open()?).stderr(open()?);
        }
        Output::Capture => {
            cmd.stdout(Stdio::piped()).stderr(Stdio::piped());
        }
        Output::Discard => {
            cmd.stdout(Stdio::null()).stderr(Stdio::null());
        }
    }
    if let Some(f) = &launch.configure {
        f(&mut cmd);
    }
    let mut child = cmd.spawn().map_err(|source| HookError::NoPwsh {
        pwsh: launch.pwsh.display().to_string(),
        source,
    })?;
    // Standard input is written from its own thread, so a script that prints
    // a lot before reading can't block against it.
    let feeder = match (&launch.stdin, child.stdin.take()) {
        (Stdin::Bytes(bytes), Some(mut pipe)) => {
            let bytes = bytes.clone();
            Some(std::thread::spawn(move || {
                let _ = pipe.write_all(&bytes.0);
            }))
        }
        _ => None,
    };
    let out = child
        .wait_with_output()
        .map_err(|e| HookError::io("wait for PowerShell", e))?;
    if let Some(t) = feeder {
        let _ = t.join();
    }
    let caught = launch.output == Output::Capture;
    Ok(Ran {
        exit: code(out.status),
        stdout: caught.then(|| String::from_utf8_lossy(&out.stdout).into_owned()),
        stderr: caught.then(|| String::from_utf8_lossy(&out.stderr).into_owned()),
    })
}

fn code(status: ExitStatus) -> i32 {
    if let Some(c) = status.code() {
        return c;
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::ExitStatusExt as _;
        if let Some(signal) = status.signal() {
            return 128 + signal;
        }
    }
    EXIT_REFUSED
}

/// Read `folder`, run it, and write `exit.json`, refusing nothing silently:
/// a folder that can't be read or a starting folder that's missing ends with
/// [`EXIT_REFUSED`], and PowerShell that can't be started with
/// [`EXIT_NO_PWSH`], each with a result saying why and that nothing ran. For a
/// host with nothing of its own to do between reading and running.
#[must_use]
pub fn execute(folder: &RunFolder, launch: &Launch) -> Ran {
    let refused = |why: String, exit: i32| {
        let _ = folder.write_refusal(&why);
        if launch.output == Output::Log
            && let Ok(mut log) = std::fs::OpenOptions::new()
                .create(true)
                .append(true)
                .open(folder.output_path())
        {
            let _ = writeln!(log, "{why}");
        }
        Ran {
            exit,
            stdout: None,
            stderr: (launch.output == Output::Capture).then_some(why),
        }
    };
    let ran = match folder.read() {
        Err(e) => refused(
            format!("The hook runner couldn't read the run ({e}). Nothing ran."),
            EXIT_REFUSED,
        ),
        Ok(r) => match run(folder, &r, launch) {
            Ok(ran) => ran,
            Err(e @ HookError::NoPwsh { .. }) => {
                refused(format!("The hook runner {e}. Nothing ran."), EXIT_NO_PWSH)
            }
            Err(e) => refused(format!("{e} Nothing ran."), EXIT_REFUSED),
        },
    };
    let _ = folder.write_exit(ran.exit);
    ran
}
