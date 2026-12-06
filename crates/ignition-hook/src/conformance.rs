//! The conformance suite (feature `conformance`): sample hooks run through the
//! runner under real `pwsh`, and every document they read or leave checked
//! against [`crate::SCHEMA`] and against what each sample must hand back.
//!
//! Ignition runs it on its own copy of the module (`tests/conformance.rs`). A
//! consumer runs it from its own tests at the version it pins, against the
//! module its machines have installed, so a runner, a module and a schema
//! that disagree are a red test rather than a surprise:
//!
//! ```no_run
//! let scratch = tempfile::tempdir().unwrap();
//! let failures = ignition_hook::conformance::run_samples(&ignition_hook::conformance::Suite::installed(), scratch.path());
//! assert!(failures.is_empty(), "{}", failures.join("\n"));
//! ```

use std::collections::BTreeMap;
use std::path::{Path, PathBuf};

use serde_json::{Value, json};

use crate::{
    Body, HookResult, Input, Launch, Module, Output, Plan, ResultRead, RunFolder, SCHEMA, execute,
};

/// The documents [`crate::SCHEMA`] describes, each one of its `$defs`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Document {
    /// `input.json`.
    Input,
    /// `run.json`.
    Run,
    /// `result.json`.
    Result,
    /// A closing question.
    ThenAsks,
    /// `exit.json`.
    Exit,
}

impl Document {
    fn def(self) -> &'static str {
        match self {
            Self::Input => "input",
            Self::Run => "run",
            Self::Result => "result",
            Self::ThenAsks => "then_asks",
            Self::Exit => "exit",
        }
    }
}

/// Check `value` against the schema's definition of `doc`.
///
/// # Errors
/// Each way it breaks the schema, with where.
pub fn validate(doc: Document, value: &Value) -> Result<(), Vec<String>> {
    let mut schema: Value =
        serde_json::from_str(SCHEMA).map_err(|e| vec![format!("the schema isn't JSON: {e}")])?;
    if let Some(o) = schema.as_object_mut() {
        o.insert(
            "$ref".into(),
            Value::String(format!("#/$defs/{}", doc.def())),
        );
    }
    let validator = jsonschema::validator_for(&schema)
        .map_err(|e| vec![format!("the schema isn't valid: {e}")])?;
    let errors: Vec<String> = validator
        .iter_errors(value)
        .map(|e| format!("{}: {e}", e.instance_path()))
        .collect();
    if errors.is_empty() {
        Ok(())
    } else {
        Err(errors)
    }
}

/// One sample hook and what its run must come to.
#[derive(Debug, Clone, PartialEq)]
pub struct Sample {
    /// Its name, which is its hook's name.
    pub name: &'static str,
    /// The hook's script.
    pub body: String,
    /// Its arguments.
    pub args: BTreeMap<String, String>,
    /// Its reason.
    pub reason: Option<String>,
    /// The state handed to it.
    pub state: Option<serde_json::Map<String, Value>>,
    /// Whether the runner also sets the legacy variables, under `SAMPLE`.
    pub legacy: bool,
    /// The exit code it must end with.
    pub exit: i32,
    /// The result it must hand back, or `None` for no result file.
    pub result: Option<Value>,
}

fn sample(name: &'static str, body: &str, exit: i32, result: Option<Value>) -> Sample {
    Sample {
        name,
        body: body.into(),
        args: BTreeMap::new(),
        reason: None,
        state: None,
        legacy: false,
        exit,
        result,
    }
}

/// The samples: every part of the result, every way a run ends, the
/// arguments document, the legacy variables, and the module's functions.
#[must_use]
pub fn samples() -> Vec<Sample> {
    let tricky = "Quotes ' \" ` $dollar ✓ “curly”";
    let mut arguments = sample(
        "arguments",
        "$in = Get-HookInput\nWrite-Result -Text $in.reason -Data ([ordered]@{ run = $in.run; hook = $in.hook; machine = (Get-HookArgument machine); title = (Get-HookArgument title); absent = (Get-HookArgument absent) })\n",
        0,
        Some(
            json!({"text": "Because.", "data": {"run": "S-arguments", "hook": "arguments", "machine": "box-1", "title": tricky, "absent": null}}),
        ),
    );
    arguments.args.insert("machine".into(), "box-1".into());
    arguments.args.insert("title".into(), tricky.into());
    arguments.reason = Some("Because.".into());

    let mut legacy = sample(
        "legacy",
        "@{ text = \"$env:SAMPLE_ITEM $env:SAMPLE_ARG_MACHINE $env:SAMPLE_REASON\"; follow_up = @(\"Check $env:SAMPLE_ARG_MACHINE\") } | ConvertTo-Json -Compress | Set-Content -LiteralPath $env:SAMPLE_RESULT -Encoding utf8NoBOM\n",
        0,
        Some(json!({"text": "S-legacy box-2 Old style.", "follow_up": ["Check box-2"]})),
    );
    legacy.args.insert("machine".into(), "box-2".into());
    legacy.reason = Some("Old style.".into());
    legacy.legacy = true;

    let mut state = sample(
        "state",
        "$count = (Get-HookInput).state.count\nWrite-Result \"was $count\" -State @{ count = $count + 1 }\n",
        0,
        Some(json!({"text": "was 1", "state": {"count": 2}})),
    );
    state.state = json!({"count": 1}).as_object().cloned();

    vec![
        sample(
            "text",
            "Step 'Working'\nDetail 'a detail'\nDone 'Finished'\nWrite-Result 'All done.'\n",
            0,
            Some(json!({"text": "All done."})),
        ),
        sample(
            "stop",
            "Step 'Checking'\nStop-Hook 'Nothing to do.' 3\nWrite-Result 'never'\n",
            3,
            Some(json!({"text": "Nothing to do."})),
        ),
        sample("exit-only", "Detail 'no result'\nexit 4\n", 4, None),
        sample("thrown", "throw 'boom'\n", 1, None),
        arguments,
        legacy,
        state,
        sample(
            "every-field",
            "Write-Result 'Every field.' -Data @{ n = 1; list = @(1, 2) } -FollowUp 'First', 'Second' -ThenAsks ([ordered]@{ title = 'Did it work?'; options = @(@('yes', 'Yes'), @('no', 'No, see my note')); recommended = 'yes' }) -State @{ lit = $true }\n",
            0,
            Some(json!({
                "text": "Every field.",
                "data": {"n": 1, "list": [1, 2]},
                "follow_up": ["First", "Second"],
                "then_asks": {"title": "Did it work?", "options": [["yes", "Yes"], ["no", "No, see my note"]], "recommended": "yes"},
                "state": {"lit": true}
            })),
        ),
        sample(
            "question-only",
            "Write-Result -ThenAsks @{ title = 'Did the screen look right?'; options = @(@('yes', 'Yes'), @('no', 'No')); notes = $false }\n",
            0,
            Some(
                json!({"then_asks": {"title": "Did the screen look right?", "options": [["yes", "Yes"], ["no", "No"]], "notes": false}}),
            ),
        ),
        sample(
            "quiet",
            "$code = Invoke-Quiet { if ($IsWindows) { cmd /c 'echo a line& exit /b 5' } else { sh -c 'echo a line; exit 5' } }\nWrite-Result \"exit $code\"\n",
            0,
            Some(json!({"text": "exit 5"})),
        ),
        sample(
            "json-command",
            "$doc = Invoke-JsonCommand (Find-Tool pwsh) '-NoLogo', '-NoProfile', '-NonInteractive', '-Command', '[ordered]@{ n = 2; s = ''two'' } | ConvertTo-Json -Compress'\nWrite-Result -Data $doc\n",
            0,
            Some(json!({"data": {"n": 2, "s": "two"}})),
        ),
        sample(
            "json-command-failed",
            "$doc = Invoke-JsonCommand (Find-Tool pwsh) '-NoLogo', '-NoProfile', '-NonInteractive', '-Command', '[ordered]@{ kept = $false } | ConvertTo-Json -Compress; exit 1' -DocumentOnFailure\nWrite-Result \"exit $LASTEXITCODE\" -Data $doc\n",
            0,
            Some(json!({"text": "exit 1", "data": {"kept": false}})),
        ),
        sample(
            "unicode",
            "Write-Result 'Ünïcødé ✓ “quotes” and a tab:\t.'\n",
            0,
            Some(json!({"text": "Ünïcødé ✓ “quotes” and a tab:\t."})),
        ),
    ]
}

/// Which `pwsh`, which module and which host library the suite runs.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Suite {
    /// The PowerShell 7 to run.
    pub pwsh: PathBuf,
    /// Where the run scripts import `Ignition.Hooks` from.
    pub module: Module,
    /// The host's own library, composed between the module and each sample
    /// as the host composes its hooks ([`crate::Script::library`]), so a
    /// library that breaks the module's functions fails the suite.
    pub library: Option<String>,
}

impl Suite {
    /// `pwsh` from the PATH and this crate's own copy of the module.
    #[must_use]
    pub fn bundled() -> Self {
        Self {
            pwsh: PathBuf::from("pwsh"),
            module: Module::bundled(),
            library: None,
        }
    }

    /// `pwsh` from the PATH and the module installed on this machine, at this
    /// crate's version or later.
    #[must_use]
    pub fn installed() -> Self {
        Self {
            pwsh: PathBuf::from("pwsh"),
            module: Module::installed(),
            library: None,
        }
    }

    /// `pwsh` from the PATH and the module this crate's [`crate::install_module`]
    /// wrote under `root` ([`Module::at`]), for a host that installs its own
    /// copy where its runs import it.
    #[must_use]
    pub fn at(root: &Path) -> Self {
        Self {
            pwsh: PathBuf::from("pwsh"),
            module: Module::at(root),
            library: None,
        }
    }

    /// The same suite with the host's library in front of every sample.
    #[must_use]
    pub fn with_library(mut self, library: impl Into<String>) -> Self {
        self.library = Some(library.into());
        self
    }
}

/// Run every sample in a folder of its own under `scratch`, and say how each
/// one that didn't conform failed. Empty is conformant.
#[must_use]
pub fn run_samples(suite: &Suite, scratch: &Path) -> Vec<String> {
    samples()
        .iter()
        .flat_map(|s| {
            run_sample(suite, s, scratch)
                .into_iter()
                .map(move |f| format!("{}: {f}", s.name))
        })
        .collect()
}

/// Run one sample, returning how it failed to conform.
#[must_use]
pub fn run_sample(suite: &Suite, sample: &Sample, scratch: &Path) -> Vec<String> {
    let mut failures = Vec::new();
    let mut input = Input::new(
        &format!("S-{}", sample.name),
        sample.name,
        "A sample hook",
        "Runs one of the conformance samples.",
        "The conformance suite",
    );
    input.args = sample.args.clone();
    input.reason = sample.reason.clone();
    input.state = sample.state.clone();
    let folder = RunFolder::new(scratch.join(sample.name));
    let mut plan = Plan::new(
        input,
        "hook.ps1",
        Body::Inline(sample.body.clone()),
        suite.module.clone(),
    );
    plan.library.clone_from(&suite.library);
    if let Err(e) = folder.prepare(&plan) {
        return vec![format!("the runner refused the sample: {e}")];
    }
    let mut launch = Launch::new().pwsh(&suite.pwsh).output(Output::Capture);
    if sample.legacy {
        match launch.legacy_env("SAMPLE") {
            Ok(l) => launch = l,
            Err(e) => return vec![e.to_string()],
        }
    }
    let ran = execute(&folder, &launch);

    for (doc, file) in [
        (Document::Input, "input.json"),
        (Document::Run, "run.json"),
        (Document::Exit, "exit.json"),
    ] {
        check_file(&mut failures, doc, &folder.path().join(file));
    }
    if ran.exit != sample.exit {
        failures.push(format!(
            "it exited {}, not {}. Its output:\n{}\n{}",
            ran.exit,
            sample.exit,
            ran.stdout.unwrap_or_default(),
            ran.stderr.unwrap_or_default()
        ));
    }
    match (folder.read_result(), &sample.result) {
        (ResultRead::Missing, None) => {}
        (ResultRead::Missing, Some(_)) => failures.push("it handed back no result".into()),
        (ResultRead::Invalid(why), _) => failures.push(format!("its result isn't valid: {why}")),
        (ResultRead::Valid(got), want) => {
            check_file(&mut failures, Document::Result, &folder.result_path());
            if let Some(q) = &got.then_asks
                && let Err(e) = q.check()
            {
                failures.push(format!("its closing question breaks its rules: {e}"));
            }
            match want {
                None => failures.push(format!(
                    "it handed back a result it shouldn't have: {got:?}"
                )),
                Some(w) => match serde_json::from_value::<HookResult>(w.clone()) {
                    Ok(w) if w == got => {}
                    Ok(w) => failures.push(format!("its result is\n  {got:?}\nnot\n  {w:?}")),
                    Err(e) => {
                        failures.push(format!("the sample's own expectation isn't a result: {e}"))
                    }
                },
            }
        }
    }
    failures
}

fn check_file(failures: &mut Vec<String>, doc: Document, path: &Path) {
    let value = match std::fs::read_to_string(path)
        .map(|raw| serde_json::from_str::<Value>(raw.trim_start_matches('\u{feff}')))
    {
        Ok(Ok(v)) => v,
        Ok(Err(e)) => return failures.push(format!("{} isn't JSON: {e}", path.display())),
        Err(e) => return failures.push(format!("{} couldn't be read: {e}", path.display())),
    };
    if let Err(errors) = validate(doc, &value) {
        failures.push(format!(
            "{} breaks the schema: {}",
            path.display(),
            errors.join("; ")
        ));
    }
}
