//! The run folder: writing a run (the script with the module's header,
//! `input.json`, `run.json`), the files a run leaves (`pid.txt`, `stopped`,
//! `declined`, `output.log`, `result.json`, `exit.json`), and where a run is.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use ignition_hook::{
    Body, Ended, HookError, Input, Module, Plan, Poll, ResultRead, RunFile, RunFolder, Script,
    StopReason, compose,
};
use serde_json::json;

fn input() -> Input {
    let mut i = Input::new(
        "R-0007",
        "tidy",
        "Tidy up",
        "Removes what is left over.",
        "An agent",
    );
    i.args.insert("days".into(), "7".into());
    i
}

fn plan(body: &str) -> Plan {
    Plan::new(
        input(),
        "tidy.ps1",
        Body::Inline(body.into()),
        Module::installed(),
    )
}

#[test]
fn prepare_writes_the_script_the_input_and_the_run_file() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R-0007"));
    let prepared = folder.prepare(&plan("Done 'tidy'")).unwrap();

    assert_eq!(prepared.script, folder.path().join("tidy.ps1"));
    let text = std::fs::read_to_string(&prepared.script).unwrap();
    assert_eq!(text, prepared.text);
    assert_eq!(
        text,
        compose(&Module::installed(), &Body::Inline("Done 'tidy'".into()))
    );

    let written =
        Input::parse(&std::fs::read_to_string(folder.path().join("input.json")).unwrap()).unwrap();
    let mut want = input();
    want.result = folder.path().join("result.json").display().to_string();
    assert_eq!(written, want, "the result's path is the folder's");

    let run: RunFile =
        serde_json::from_str(&std::fs::read_to_string(folder.path().join("run.json")).unwrap())
            .unwrap();
    assert_eq!(
        run,
        RunFile {
            contract: 1,
            script: "tidy.ps1".into(),
            host: None
        }
    );
}

#[test]
fn prepare_empties_an_earlier_run_first() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R"));
    folder.prepare(&plan("one")).unwrap();
    std::fs::write(folder.path().join("exit.json"), r#"{"exit":0}"#).unwrap();
    std::fs::write(folder.path().join("output.log"), "old").unwrap();
    folder.prepare(&plan("two")).unwrap();
    let mut names: Vec<String> = std::fs::read_dir(folder.path())
        .unwrap()
        .map(|e| e.unwrap().file_name().to_string_lossy().into_owned())
        .collect();
    names.sort();
    assert_eq!(names, ["input.json", "run.json", "tidy.ps1"]);
}

#[test]
fn prepare_refuses_a_bad_input_before_touching_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R"));
    folder.prepare(&plan("one")).unwrap();
    let mut bad = plan("two");
    bad.input.hook = "Not A Name".into();
    assert!(matches!(folder.prepare(&bad), Err(HookError::Invalid(why)) if why.contains("`hook`")));
    assert!(
        folder.path().join("tidy.ps1").exists(),
        "the earlier run is untouched"
    );
    assert!(
        std::fs::read_to_string(folder.path().join("tidy.ps1"))
            .unwrap()
            .ends_with("one\n")
    );
}

#[test]
fn the_script_is_a_plain_ps1_file_name() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R"));
    for bad in [
        "",
        "x.txt",
        "../x.ps1",
        "a/b.ps1",
        "a\\b.ps1",
        "C:x.ps1",
        ".ps1",
        "input.ps1x",
        "run.json",
    ] {
        let mut p = plan("x");
        p.script = bad.into();
        assert!(
            matches!(folder.prepare(&p), Err(HookError::Invalid(why)) if why.contains("script")),
            "{bad:?}"
        );
    }
    let mut p = plan("x");
    p.script = "hook.PS1".into();
    folder.prepare(&p).unwrap();
}

#[test]
fn host_extras_travel_in_the_run_file_and_must_be_an_object() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R"));
    let mut p = plan("x");
    p.host = Some(
        json!({"ticket": "t-1", "needs": [{"name": "a/b"}]})
            .as_object()
            .unwrap()
            .clone(),
    );
    folder.prepare(&p).unwrap();
    let run = folder.read().unwrap();
    assert_eq!(run.file.host, p.host);
    assert_eq!(run.input.run, "R-0007");
    assert_eq!(run.script_path(&folder), folder.path().join("tidy.ps1"));

    std::fs::write(
        folder.path().join("run.json"),
        r#"{"contract":1,"script":"tidy.ps1","host":[1]}"#,
    )
    .unwrap();
    assert!(folder.read().is_err());
}

#[test]
fn reading_a_run_refuses_what_is_missing_or_not_valid() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R"));
    assert!(matches!(folder.read(), Err(e) if e.to_string().contains("run.json")));
    folder.prepare(&plan("x")).unwrap();
    std::fs::write(
        folder.path().join("run.json"),
        r#"{"contract":2,"script":"tidy.ps1"}"#,
    )
    .unwrap();
    assert!(matches!(folder.read(), Err(HookError::Invalid(why)) if why.contains("contract")));
    std::fs::write(
        folder.path().join("run.json"),
        r#"{"contract":1,"script":"../evil.ps1"}"#,
    )
    .unwrap();
    assert!(matches!(folder.read(), Err(HookError::Invalid(why)) if why.contains("script")));
    std::fs::write(
        folder.path().join("run.json"),
        r#"{"contract":1,"script":"tidy.ps1","x":1}"#,
    )
    .unwrap();
    assert!(matches!(folder.read(), Err(HookError::Invalid(why)) if why.contains("x")));
    std::fs::write(
        folder.path().join("run.json"),
        r#"{"contract":1,"script":"tidy.ps1"}"#,
    )
    .unwrap();
    std::fs::remove_file(folder.path().join("input.json")).unwrap();
    assert!(matches!(folder.read(), Err(e) if e.to_string().contains("input.json")));
}

#[test]
fn the_files_a_run_leaves_are_named() {
    let folder = RunFolder::new(Path::new("x"));
    assert_eq!(folder.input_path(), Path::new("x").join("input.json"));
    assert_eq!(folder.result_path(), Path::new("x").join("result.json"));
    assert_eq!(folder.output_path(), Path::new("x").join("output.log"));
    assert_eq!(folder.exit_path(), Path::new("x").join("exit.json"));
}

#[test]
fn the_pid_the_stop_and_the_decline_are_marked() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    assert_eq!(folder.read_pid(), None);
    folder.write_pid(4321).unwrap();
    assert_eq!(folder.read_pid(), Some(4321));
    std::fs::write(tmp.path().join("pid.txt"), "not a pid").unwrap();
    assert_eq!(folder.read_pid(), None);
    assert!(!folder.stopped());
    folder.mark_stopped().unwrap();
    assert!(folder.stopped());
    assert_eq!(folder.declined(), None);
    folder.mark_declined("the prompt was cancelled").unwrap();
    assert_eq!(
        folder.declined().as_deref(),
        Some("the prompt was cancelled")
    );
}

#[test]
fn the_exit_is_written_whole_and_read_back() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    assert!(matches!(folder.read_exit(), Ok(None)));
    assert!(folder.ended_ago().is_none());
    folder.write_exit(3).unwrap();
    assert_eq!(folder.read_exit().unwrap(), Some(3));
    assert!(!tmp.path().join("exit.json.tmp").exists());
    assert_eq!(
        std::fs::read_to_string(tmp.path().join("exit.json")).unwrap(),
        r#"{"exit":3}"#
    );
    assert!(folder.ended_ago().is_some());
    folder.write_exit(0).unwrap();
    assert_eq!(
        folder.read_exit().unwrap(),
        Some(0),
        "a second write replaces the first"
    );
    std::fs::write(tmp.path().join("exit.json"), "{").unwrap();
    assert!(folder.read_exit().is_err());
}

#[test]
fn the_result_is_read_from_the_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    assert_eq!(folder.read_result(), ResultRead::Missing);
    assert_eq!(folder.read_result_raw(), None);
    folder.write_refusal("Nothing ran.").unwrap();
    assert_eq!(
        folder.read_result_raw().as_deref(),
        Some(r#"{"text":"Nothing ran."}"#)
    );
    assert!(
        matches!(folder.read_result(), ResultRead::Valid(r) if r.text.as_deref() == Some("Nothing ran."))
    );
    std::fs::write(tmp.path().join("result.json"), "{oops").unwrap();
    assert!(matches!(folder.read_result(), ResultRead::Invalid(_)));
}

// ── Where a run is ─────────────────────────────────────────────────────────

const GRACE: u64 = 60;

#[test]
fn an_exit_file_means_it_ended() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    folder.write_pid(1).unwrap();
    folder.write_exit(4).unwrap();
    assert_eq!(
        folder.poll(|_| true, 0, GRACE),
        Poll::Ended(Ended::Exited(4))
    );
}

#[test]
fn an_exit_file_that_is_not_valid_is_reported_not_guessed() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    std::fs::write(tmp.path().join("exit.json"), "garbage").unwrap();
    assert!(matches!(
        folder.poll(|_| true, 0, GRACE),
        Poll::Ended(Ended::Unreadable(_))
    ));
}

#[test]
fn a_declined_prompt_before_any_start_is_a_stop() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    folder.mark_declined("cancelled").unwrap();
    assert_eq!(
        folder.poll(|_| true, 0, GRACE),
        Poll::Ended(Ended::Stopped(StopReason::Declined("cancelled".into())))
    );
}

#[test]
fn a_live_helper_is_running() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    folder.write_pid(77).unwrap();
    let mut asked = None;
    assert_eq!(
        folder.poll(
            |pid| {
                asked = Some(pid);
                true
            },
            999,
            GRACE
        ),
        Poll::Running
    );
    assert_eq!(asked, Some(77));
}

#[test]
fn a_gone_helper_is_a_stop_by_him_or_a_lost_terminal() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    folder.write_pid(77).unwrap();
    assert_eq!(
        folder.poll(|_| false, 0, GRACE),
        Poll::Ended(Ended::Stopped(StopReason::HelperGone))
    );
    folder.mark_stopped().unwrap();
    assert_eq!(
        folder.poll(|_| false, 0, GRACE),
        Poll::Ended(Ended::Stopped(StopReason::ByUser))
    );
}

#[test]
fn a_helper_that_never_starts_is_called_off_after_the_grace() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    assert_eq!(folder.poll(|_| true, GRACE - 1, GRACE), Poll::Running);
    assert_eq!(
        folder.poll(|_| true, GRACE, GRACE),
        Poll::Ended(Ended::Stopped(StopReason::NeverStarted {
            grace_secs: GRACE
        }))
    );
}

// ── The log ────────────────────────────────────────────────────────────────

#[test]
fn the_log_is_read_from_where_it_left_off() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    assert_eq!(folder.read_output(0, 1024), (String::new(), 0));
    std::fs::write(folder.output_path(), "one\ntwo\n").unwrap();
    let (text, next) = folder.read_output(0, 1024);
    assert_eq!((text.as_str(), next), ("one\ntwo\n", 8));
    let (text, next) = folder.read_output(4, 1024);
    assert_eq!((text.as_str(), next), ("two\n", 8));
    assert_eq!(folder.read_output(8, 1024), (String::new(), 8));
}

#[test]
fn the_log_gives_at_most_its_tail() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    std::fs::write(folder.output_path(), "0123456789").unwrap();
    assert_eq!(folder.read_output(0, 4), ("6789".to_string(), 10));
}

#[test]
fn the_log_never_splits_a_character() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    // "a✓" is a, then three bytes; the last byte is still to come.
    let mut bytes = "a✓".as_bytes().to_vec();
    let last = bytes.pop().unwrap();
    std::fs::write(folder.output_path(), &bytes).unwrap();
    let (text, next) = folder.read_output(0, 1024);
    assert_eq!((text.as_str(), next), ("a", 1));
    bytes.push(last);
    std::fs::write(folder.output_path(), &bytes).unwrap();
    assert_eq!(folder.read_output(next, 1024), ("✓".to_string(), 4));
}

// ── The run script ─────────────────────────────────────────────────────────

#[test]
fn the_header_stops_on_errors_and_imports_the_installed_module_by_version() {
    let text = compose(&Module::installed(), &Body::Inline("Done 'x'".into()));
    let version = env!("CARGO_PKG_VERSION");
    assert!(text.contains("$ErrorActionPreference = 'Stop'"), "{text}");
    assert!(
        text.contains(&format!(
            "Import-Module -Name 'Ignition.Hooks' -MinimumVersion '{version}' -ErrorAction Stop"
        )),
        "{text}"
    );
    assert!(text.contains("exit 126"), "{text}");
    assert!(text.ends_with("Done 'x'\n"), "{text}");
    let erroring = text.find("$ErrorActionPreference").unwrap();
    let import = text.find("Import-Module").unwrap();
    let body = text.find("Done 'x'").unwrap();
    assert!(erroring < import && import < body);
}

#[test]
fn a_module_by_path_is_quoted_whatever_the_path_holds() {
    let module = Module::Path("/odd/it's ’here’/Ignition.Hooks.psd1".into());
    let text = compose(&module, &Body::Inline(String::new()));
    assert!(
        text.contains(
            "Import-Module -Name '/odd/it''s ’’here’’/Ignition.Hooks.psd1' -ErrorAction Stop"
        ),
        "{text}"
    );
}

#[test]
fn a_dot_sourced_script_runs_in_place_and_carries_its_exit_code_out() {
    let text = compose(
        &Module::installed(),
        &Body::DotSource("/repo/scripts/it's.ps1".into()),
    );
    assert!(
        text.ends_with(
            "$global:LASTEXITCODE = 0\n. '/repo/scripts/it''s.ps1'\nexit $LASTEXITCODE\n"
        ),
        "{text}"
    );
}

#[test]
fn the_bundled_module_is_the_crates_own() {
    let Module::Path(p) = Module::bundled() else {
        panic!("a path")
    };
    assert!(
        p.ends_with(
            Path::new("powershell")
                .join("Ignition.Hooks")
                .join("Ignition.Hooks.psd1")
        )
    );
    assert!(p.is_file(), "{}", p.display());
    assert_eq!(
        Module::installed(),
        Module::Installed {
            min_version: env!("CARGO_PKG_VERSION").into()
        }
    );
}

// ── The host's library and remedy ──────────────────────────────────────────

#[test]
fn the_hosts_library_comes_after_the_import_and_before_the_hook() {
    let mut script = Script::new(Module::installed(), Body::Inline("Use-It\n".into()));
    script.library = Some("function Use-It { Done 'used' }".into());
    let text = script.compose();
    let import = text.find("Import-Module").unwrap();
    let library = text.find("function Use-It").unwrap();
    let body = text.rfind("Use-It\n").unwrap();
    assert!(import < library && library < body, "{text}");
    assert!(text.contains("# --- the host's library"), "{text}");
    assert!(text.ends_with("Use-It\n"), "{text}");
}

#[test]
fn without_a_library_or_remedy_the_script_is_what_compose_writes() {
    let body = Body::Inline("Done 'x'".into());
    let mut script = Script::new(Module::installed(), body.clone());
    assert_eq!(script.compose(), compose(&Module::installed(), &body));
    script.library = Some("  \n".into());
    script.remedy = Some(" ".into());
    assert_eq!(
        script.compose(),
        compose(&Module::installed(), &body),
        "blank is none"
    );
}

#[test]
fn the_remedy_follows_why_quoted_whatever_it_holds() {
    let mut script = Script::new(Module::installed(), Body::Inline(String::new()));
    script.remedy = Some("Reinstall it, then press ‘Run’ again.".into());
    let text = script.compose();
    assert!(
        text.contains("$why = \"$why $('Reinstall it, then press ‘‘Run’’ again.')\""),
        "{text}"
    );
    let why = text.find("$why = \"The hook").unwrap();
    let remedy = text.find("$why = \"$why").unwrap();
    let written = text.find("[Console]::Error.WriteLine($why)").unwrap();
    assert!(why < remedy && remedy < written, "{text}");
}

#[test]
fn a_plan_writes_its_library_and_remedy() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("R-0007"));
    let mut p = plan("Done 'tidy'");
    p.library = Some("function Use-It { }".into());
    p.remedy = Some("Do this.".into());
    let prepared = folder.prepare(&p).unwrap();
    assert_eq!(prepared.text, p.script().compose());
    assert!(prepared.text.contains("function Use-It"));
    assert!(prepared.text.contains("'Do this.'"));
}

#[test]
fn a_module_at_a_root_is_where_install_module_puts_it() {
    let tmp = tempfile::tempdir().unwrap();
    let at = ignition_hook::install_module(tmp.path()).unwrap();
    let Module::Path(p) = Module::at(tmp.path()) else {
        panic!("a path")
    };
    assert_eq!(p, at.join("Ignition.Hooks.psd1"));
    assert!(p.is_file());
}
