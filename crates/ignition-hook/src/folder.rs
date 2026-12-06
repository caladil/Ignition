//! The run folder: what a host writes before a run, what the run leaves, and
//! where a run is.

use std::path::{Path, PathBuf};

use serde::{Deserialize, Serialize};

use crate::input::CONTRACT;
use crate::result::{ExitFile, ResultRead};
use crate::script::{Body, Module, Script};
use crate::{HookError, Input};

const INPUT: &str = "input.json";
const RUN: &str = "run.json";
const PID: &str = "pid.txt";
const STOPPED: &str = "stopped";
const DECLINED: &str = "declined";
const OUTPUT: &str = "output.log";
const RESULT: &str = "result.json";
const EXIT: &str = "exit.json";

/// `run.json`: what the runner runs, and the host's own extras (a ticket, the
/// secrets a hook needs: anything the host's helper reads and the hook
/// doesn't). An unknown field is refused.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(remote = "Self", deny_unknown_fields)]
pub struct RunFile {
    /// The document's version, [`CONTRACT`].
    pub contract: u32,
    /// The run script's file name, inside the run folder: a plain `.ps1`
    /// name.
    pub script: String,
    /// The host's own extras, an object this crate carries and never reads.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub host: Option<serde_json::Map<String, serde_json::Value>>,
}

crate::map_only!(RunFile, "a run file");

impl RunFile {
    fn check(&self) -> Result<(), HookError> {
        if self.contract != CONTRACT {
            return Err(HookError::Invalid(format!(
                "the run file's `contract` is {CONTRACT}, the version this build reads; it says {}.",
                self.contract
            )));
        }
        check_script_name(&self.script)
    }
}

/// A plain file name ending `.ps1` (any case), with something before it.
fn check_script_name(name: &str) -> Result<(), HookError> {
    let plain = !name.contains(['/', '\\', ':', '\0']) && name != "." && name != "..";
    let ps1 = name.len() > 4 && name.to_ascii_lowercase().ends_with(".ps1");
    if plain && ps1 {
        Ok(())
    } else {
        Err(HookError::Invalid(format!(
            "the run script is a plain file name ending `.ps1`; {name:?} isn't one."
        )))
    }
}

/// What a host asks a run folder to hold.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Plan {
    /// The hook's arguments document; its `result` is set to the folder's.
    pub input: Input,
    /// The run script's file name: a plain `.ps1` name.
    pub script: String,
    /// The hook.
    pub body: Body,
    /// Where the run script imports `Ignition.Hooks` from.
    pub module: Module,
    /// The host's own PowerShell, between the module and the hook
    /// ([`Script::library`]).
    pub library: Option<String>,
    /// What the person does when the module won't load ([`Script::remedy`]).
    pub remedy: Option<String>,
    /// The host's own extras for `run.json`.
    pub host: Option<serde_json::Map<String, serde_json::Value>>,
}

impl Plan {
    /// A plan with no library, no remedy and no host extras.
    #[must_use]
    pub fn new(input: Input, script: &str, body: Body, module: Module) -> Self {
        Self {
            input,
            script: script.into(),
            body,
            module,
            library: None,
            remedy: None,
            host: None,
        }
    }

    /// The run script this plan writes.
    #[must_use]
    pub fn script(&self) -> Script {
        Script {
            module: self.module.clone(),
            library: self.library.clone(),
            remedy: self.remedy.clone(),
            body: self.body.clone(),
        }
    }
}

/// What [`RunFolder::prepare`] wrote.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Prepared {
    /// The run script's path.
    pub script: PathBuf,
    /// The run script's text, as written (for a host that hashes it).
    pub text: String,
}

/// A run as its folder holds it.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Run {
    /// `run.json`.
    pub file: RunFile,
    /// `input.json`.
    pub input: Input,
}

impl Run {
    /// The run script's path in `folder`.
    #[must_use]
    pub fn script_path(&self, folder: &RunFolder) -> PathBuf {
        folder.path().join(&self.file.script)
    }
}

/// Why a run stopped before its script ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum StopReason {
    /// The host's administrator prompt was declined or failed, so nothing
    /// ran; what the prompt said, as the host wrote it.
    Declined(String),
    /// The person stopped it (`stopped` is in the folder).
    ByUser,
    /// The helper's process is gone without an exit file: its terminal was
    /// closed, or it was killed.
    HelperGone,
    /// The helper never wrote its pid within the grace the host allows.
    NeverStarted {
        /// The grace, in seconds.
        grace_secs: u64,
    },
}

/// How a run ended.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Ended {
    /// The script ended with this exit code.
    Exited(i32),
    /// It stopped before the script ended, with no exit code.
    Stopped(StopReason),
    /// `exit.json` is there but isn't valid: the run ended, how is unknown.
    Unreadable(String),
}

/// Where a run is.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Poll {
    /// Still running, or not yet started within the grace.
    Running,
    /// Ended.
    Ended(Ended),
}

/// A run's folder.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct RunFolder {
    dir: PathBuf,
}

impl RunFolder {
    /// The folder at `dir`; nothing is touched until [`RunFolder::prepare`].
    #[must_use]
    pub fn new(dir: impl Into<PathBuf>) -> Self {
        Self { dir: dir.into() }
    }

    /// The folder.
    #[must_use]
    pub fn path(&self) -> &Path {
        &self.dir
    }

    /// `input.json`, the hook's arguments document.
    #[must_use]
    pub fn input_path(&self) -> PathBuf {
        self.dir.join(INPUT)
    }

    /// `result.json`, where the hook writes its result.
    #[must_use]
    pub fn result_path(&self) -> PathBuf {
        self.dir.join(RESULT)
    }

    /// `output.log`, the run's output when it goes to the log.
    #[must_use]
    pub fn output_path(&self) -> PathBuf {
        self.dir.join(OUTPUT)
    }

    /// `exit.json`, how the run ended.
    #[must_use]
    pub fn exit_path(&self) -> PathBuf {
        self.dir.join(EXIT)
    }

    /// Write a run: check the plan, empty the folder of any earlier run, then
    /// write the run script ([`Plan::script`]), `input.json` (its `result` the
    /// folder's) and `run.json`. A plan that isn't valid leaves the folder
    /// untouched.
    ///
    /// # Errors
    /// [`HookError::Invalid`] for the plan; [`HookError::Io`] for the folder.
    pub fn prepare(&self, plan: &Plan) -> Result<Prepared, HookError> {
        check_script_name(&plan.script)?;
        let mut input = plan.input.clone();
        input.result = self.result_path().display().to_string();
        input.check()?;
        let file = RunFile {
            contract: CONTRACT,
            script: plan.script.clone(),
            host: plan.host.clone(),
        };
        let run_json =
            serde_json::to_string_pretty(&file).map_err(|e| HookError::Invalid(e.to_string()))?;
        let text = plan.script().compose();

        if self.dir.exists() {
            std::fs::remove_dir_all(&self.dir).map_err(|e| {
                HookError::io(format!("empty the run folder {}", self.dir.display()), e)
            })?;
        }
        std::fs::create_dir_all(&self.dir)
            .map_err(|e| HookError::io(format!("make the run folder {}", self.dir.display()), e))?;
        let script = self.dir.join(&plan.script);
        write(&script, &text, "write the run script")?;
        write(
            &self.input_path(),
            &input.to_json(),
            "write the arguments document",
        )?;
        write(&self.dir.join(RUN), &run_json, "write the run file")?;
        Ok(Prepared { script, text })
    }

    /// Read the run: `run.json` and `input.json`, each checked.
    ///
    /// # Errors
    /// A file missing ([`HookError::Io`], naming it) or not valid
    /// ([`HookError::Invalid`]).
    pub fn read(&self) -> Result<Run, HookError> {
        let raw = std::fs::read_to_string(self.dir.join(RUN))
            .map_err(|e| HookError::io(format!("read {RUN}"), e))?;
        let file: RunFile = serde_json::from_str(raw.trim_start_matches('\u{feff}'))
            .map_err(|e| HookError::Invalid(format!("the run file ({RUN}) isn't valid: {e}")))?;
        file.check()?;
        let raw = std::fs::read_to_string(self.input_path())
            .map_err(|e| HookError::io(format!("read {INPUT}"), e))?;
        let input = Input::parse(&raw)?;
        Ok(Run { file, input })
    }

    /// Record the helper's process id.
    ///
    /// # Errors
    /// It couldn't be written.
    pub fn write_pid(&self, pid: u32) -> Result<(), HookError> {
        write(&self.dir.join(PID), &pid.to_string(), "write the run's pid")
    }

    /// The helper's process id, if it has written a valid one.
    #[must_use]
    pub fn read_pid(&self) -> Option<u32> {
        std::fs::read_to_string(self.dir.join(PID))
            .ok()
            .and_then(|s| s.trim().parse().ok())
    }

    /// Mark that the person stopped the run.
    ///
    /// # Errors
    /// It couldn't be written.
    pub fn mark_stopped(&self) -> Result<(), HookError> {
        write(&self.dir.join(STOPPED), "", "mark the run stopped")
    }

    /// Whether the person stopped the run.
    #[must_use]
    pub fn stopped(&self) -> bool {
        self.dir.join(STOPPED).exists()
    }

    /// Mark that the host's administrator prompt was declined, with what it
    /// said.
    ///
    /// # Errors
    /// It couldn't be written.
    pub fn mark_declined(&self, why: &str) -> Result<(), HookError> {
        write(&self.dir.join(DECLINED), why, "mark the run declined")
    }

    /// What the declined prompt said, if it was declined.
    #[must_use]
    pub fn declined(&self) -> Option<String> {
        std::fs::read_to_string(self.dir.join(DECLINED)).ok()
    }

    /// Write `exit.json` whole, then rename it into place, so a reader never
    /// sees half of it.
    ///
    /// # Errors
    /// It couldn't be written.
    pub fn write_exit(&self, code: i32) -> Result<(), HookError> {
        let tmp = self.dir.join("exit.json.tmp");
        let text = serde_json::to_string(&ExitFile { exit: code })
            .map_err(|e| HookError::Invalid(e.to_string()))?;
        write(&tmp, &text, "write the exit file")?;
        std::fs::rename(&tmp, self.exit_path())
            .map_err(|e| HookError::io("move the exit file into place", e))
    }

    /// The exit code, once `exit.json` is there.
    ///
    /// # Errors
    /// [`HookError::Invalid`]: the file is there but isn't valid.
    pub fn read_exit(&self) -> Result<Option<i32>, HookError> {
        match std::fs::read_to_string(self.exit_path()) {
            Ok(raw) => ExitFile::parse(&raw).map(|e| Some(e.exit)),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
            Err(e) => Err(HookError::io(format!("read {EXIT}"), e)),
        }
    }

    /// How long ago the run ended, by its exit file, if it has ended.
    #[must_use]
    pub fn ended_ago(&self) -> Option<std::time::Duration> {
        std::fs::metadata(self.exit_path())
            .and_then(|m| m.modified())
            .ok()
            .and_then(|t| t.elapsed().ok())
    }

    /// `result.json`'s text, if there is one.
    #[must_use]
    pub fn read_result_raw(&self) -> Option<String> {
        std::fs::read_to_string(self.result_path()).ok()
    }

    /// `result.json`, read.
    #[must_use]
    pub fn read_result(&self) -> ResultRead {
        ResultRead::parse(self.read_result_raw().as_deref())
    }

    /// Write a result holding only `text`: why nothing ran, when the runner
    /// refuses before the hook starts.
    ///
    /// # Errors
    /// It couldn't be written.
    pub fn write_refusal(&self, text: &str) -> Result<(), HookError> {
        let json = serde_json::json!({ "text": text }).to_string();
        write(&self.result_path(), &json, "write the result")
    }

    /// Where the run is. `alive` says whether a process is still running;
    /// `since_secs` is how long ago the run was asked for; `grace_secs` is how
    /// long the helper may take to write its pid.
    ///
    /// An exit file means it ended; a declined prompt with no pid means it
    /// stopped; a pid whose process is gone means it stopped (by the person
    /// if `stopped` is there), unless the exit file arrived meanwhile; no pid
    /// after the grace means it never started.
    #[must_use]
    pub fn poll(
        &self,
        mut alive: impl FnMut(u32) -> bool,
        since_secs: u64,
        grace_secs: u64,
    ) -> Poll {
        let ended = |f: &Self| match f.read_exit() {
            Ok(Some(code)) => Some(Poll::Ended(Ended::Exited(code))),
            Ok(None) => None,
            Err(e) => Some(Poll::Ended(Ended::Unreadable(e.to_string()))),
        };
        if let Some(p) = ended(self) {
            return p;
        }
        let pid = self.read_pid();
        if pid.is_none()
            && let Some(why) = self.declined()
        {
            return Poll::Ended(Ended::Stopped(StopReason::Declined(why)));
        }
        match pid {
            Some(pid) if alive(pid) => Poll::Running,
            Some(_) => ended(self).unwrap_or_else(|| {
                Poll::Ended(Ended::Stopped(if self.stopped() {
                    StopReason::ByUser
                } else {
                    StopReason::HelperGone
                }))
            }),
            None if since_secs >= grace_secs => {
                Poll::Ended(Ended::Stopped(StopReason::NeverStarted { grace_secs }))
            }
            None => Poll::Running,
        }
    }

    /// Up to `max` bytes of the log from byte `from`, and where to read next.
    /// Starts later than `from` when more than `max` has piled up, and hands
    /// over whole characters only: a character split at the end is read the
    /// next time.
    #[must_use]
    pub fn read_output(&self, from: u64, max: u64) -> (String, u64) {
        use std::io::{Read as _, Seek as _, SeekFrom};
        let Ok(mut f) = std::fs::File::open(self.output_path()) else {
            return (String::new(), from);
        };
        let len = f.metadata().map_or(0, |m| m.len());
        let start = from.max(len.saturating_sub(max)).min(len);
        let mut bytes = Vec::new();
        if f.seek(SeekFrom::Start(start)).is_ok() {
            let _ = f.take(len - start).read_to_end(&mut bytes);
        }
        let mut keep = bytes.len();
        while keep > 0 && std::str::from_utf8(&bytes[..keep]).is_err() && bytes.len() - keep < 4 {
            keep -= 1;
        }
        (
            String::from_utf8_lossy(&bytes[..keep]).into_owned(),
            start + keep as u64,
        )
    }
}

fn write(path: &Path, text: &str, doing: &str) -> Result<(), HookError> {
    std::fs::write(path, text).map_err(|e| HookError::io(doing, e))
}
