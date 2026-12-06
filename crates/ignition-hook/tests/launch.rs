//! Launching a hook for real: PowerShell 7 out of process, the module
//! imported from this crate's own copy, the exit code and the output caught.
//! These tests need `pwsh` on the PATH and fail, saying so, without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::sync::Arc;
use std::sync::atomic::{AtomicBool, Ordering};

use ignition_hook::{
    Body, EXIT_NO_MODULE, EXIT_NO_PWSH, HookError, Input, Launch, Module, Output, Plan, ResultRead,
    RunFolder, execute, run,
};

fn input() -> Input {
    Input::new("R-0001", "sample", "A sample", "Runs a sample.", "A test")
}

fn prepared(dir: &Path, i: Input, body: &str) -> RunFolder {
    let folder = RunFolder::new(dir.join("run"));
    folder
        .prepare(&Plan::new(
            i,
            "hook.ps1",
            Body::Inline(body.into()),
            Module::bundled(),
        ))
        .unwrap();
    folder
}

fn captured() -> Launch {
    Launch::new().output(Output::Capture)
}

fn text(folder: &RunFolder) -> Option<String> {
    match folder.read_result() {
        ResultRead::Valid(r) => r.text,
        other => panic!("expected a valid result, got {other:?}"),
    }
}

#[test]
fn a_hook_runs_and_hands_back_its_result_and_exit() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Step 'Working'\nDone 'Finished'\nWrite-Result 'all done'\n",
    );
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 0, "{ran:?}");
    assert_eq!(folder.read_exit().unwrap(), Some(0));
    assert_eq!(text(&folder).as_deref(), Some("all done"));
    let out = ran.stdout.unwrap();
    assert!(out.contains("Working") && out.contains("Finished"), "{out}");
}

#[test]
fn the_exit_code_is_the_scripts() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(tmp.path(), input(), "exit 7\n");
    assert_eq!(execute(&folder, &captured()).exit, 7);
    assert_eq!(folder.read_exit().unwrap(), Some(7));
    assert_eq!(folder.read_result(), ResultRead::Missing);
}

#[test]
fn stop_hook_ends_the_run_with_its_code_and_why() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Stop-Hook 'no such machine' 3\nWrite-Result 'never'\n",
    );
    assert_eq!(execute(&folder, &captured()).exit, 3);
    assert_eq!(text(&folder).as_deref(), Some("no such machine"));
}

#[test]
fn a_thrown_error_fails_the_run() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Get-Item -LiteralPath '/no/such/thing/anywhere'\nWrite-Result 'never'\n",
    );
    assert_eq!(execute(&folder, &captured()).exit, 1);
    assert_eq!(folder.read_result(), ResultRead::Missing);
}

#[test]
fn a_dot_sourced_script_keeps_its_stop_hook_code() {
    // A dot-sourced script's `exit` ends only that script, so the wrapper
    // carries the code out; a wrapper ending `exit 0` once reported a stopped
    // run as finished.
    let tmp = tempfile::tempdir().unwrap();
    let scripts = tmp.path().join("scripts");
    std::fs::create_dir_all(&scripts).unwrap();
    std::fs::write(
        scripts.join("neighbour.ps1"),
        "function Hello { 'neighbour' }\n",
    )
    .unwrap();
    std::fs::write(
        scripts.join("own.ps1"),
        ". (Join-Path $PSScriptRoot 'neighbour.ps1')\nDetail (Hello)\nStop-Hook 'refused' 5\n",
    )
    .unwrap();
    let folder = RunFolder::new(tmp.path().join("run"));
    folder
        .prepare(&Plan::new(
            input(),
            "hook.ps1",
            Body::DotSource(scripts.join("own.ps1")),
            Module::bundled(),
        ))
        .unwrap();
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 5, "{ran:?}");
    assert!(ran.stdout.unwrap().contains("neighbour"));
    assert_eq!(text(&folder).as_deref(), Some("refused"));

    std::fs::write(
        scripts.join("own.ps1"),
        "Detail 'no exit of its own'\n$global:LASTEXITCODE = 9\n",
    )
    .unwrap();
    assert_eq!(
        execute(&folder, &captured()).exit,
        9,
        "the script's last exit code is the run's"
    );
}

#[test]
fn the_script_starts_in_the_folder_when_given_else_in_the_run_folder() {
    let tmp = tempfile::tempdir().unwrap();
    let project = tmp.path().join("project");
    std::fs::create_dir_all(&project).unwrap();
    let mut i = input();
    i.folder = Some(project.display().to_string());
    let folder = prepared(tmp.path(), i, "Write-Result (Get-Location).Path\n");
    assert_eq!(execute(&folder, &captured()).exit, 0);
    assert_eq!(
        same(&text(&folder).unwrap()),
        same(&project.display().to_string())
    );

    let folder = prepared(tmp.path(), input(), "Write-Result (Get-Location).Path\n");
    assert_eq!(execute(&folder, &captured()).exit, 0);
    assert_eq!(
        same(&text(&folder).unwrap()),
        same(&folder.path().display().to_string())
    );
}

fn same(p: &str) -> PathBuf {
    std::fs::canonicalize(p).unwrap()
}

#[test]
fn a_folder_that_does_not_exist_is_refused_and_nothing_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let mut i = input();
    i.folder = Some(tmp.path().join("gone").display().to_string());
    let folder = prepared(tmp.path(), i, "Write-Result 'ran'\n");
    let run_file = folder.read().unwrap();
    assert!(
        matches!(run(&folder, &run_file, &captured()), Err(HookError::Invalid(why)) if why.contains("gone"))
    );
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 1);
    let t = text(&folder).unwrap();
    assert!(t.contains("gone") && t.contains("Nothing ran"), "{t}");
}

#[test]
fn a_run_folder_that_cannot_be_read_is_refused_and_nothing_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path());
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 1);
    assert_eq!(folder.read_exit().unwrap(), Some(1));
    assert!(text(&folder).unwrap().contains("Nothing ran"));
}

#[test]
fn the_hook_reads_its_arguments_from_one_document() {
    let tmp = tempfile::tempdir().unwrap();
    let mut i = input();
    i.reason = Some("because".into());
    i.args.insert("machine".into(), "box-1".into());
    i.args
        .insert("title".into(), "Quotes ' \" `n $x and ✓".into());
    let folder = prepared(
        tmp.path(),
        i,
        "$in = Get-HookInput\nWrite-Result -Text $in.reason -Data @{ machine = (Get-HookArgument machine); title = (Get-HookArgument title); none = (Get-HookArgument absent); run = $in.run; path = $env:IGNITION_HOOK_INPUT }\n",
    );
    assert_eq!(execute(&folder, &captured()).exit, 0);
    let ResultRead::Valid(r) = folder.read_result() else {
        panic!()
    };
    assert_eq!(r.text.as_deref(), Some("because"));
    let d = r.data.unwrap();
    assert_eq!(d["machine"], "box-1");
    assert_eq!(d["title"], "Quotes ' \" `n $x and ✓");
    assert!(d["none"].is_null());
    assert_eq!(d["run"], "R-0001");
    assert_eq!(
        same(d["path"].as_str().unwrap()),
        same(&folder.input_path().display().to_string())
    );
}

#[test]
fn legacy_variables_are_set_only_when_asked_for() {
    let tmp = tempfile::tempdir().unwrap();
    let mut i = input();
    i.args.insert("machine".into(), "box-1".into());
    let body = "@{ text = \"$env:SAMPLE_ARG_MACHINE|$env:SAMPLE_ITEM|$env:SAMPLE_AGENT|$([bool]$env:SAMPLE_RESULT)\" } | ConvertTo-Json -Compress | Set-Content -LiteralPath $env:SAMPLE_RESULT -Encoding utf8NoBOM\n";
    let folder = prepared(tmp.path(), i.clone(), body);
    assert_eq!(
        execute(&folder, &captured().legacy_env("SAMPLE").unwrap()).exit,
        0
    );
    assert_eq!(text(&folder).as_deref(), Some("box-1|R-0001|A test|True"));

    let folder = prepared(
        tmp.path(),
        i,
        "Write-Result \"[$env:SAMPLE_ARG_MACHINE][$env:SAMPLE_RESULT]\"\n",
    );
    assert_eq!(execute(&folder, &captured()).exit, 0);
    assert_eq!(text(&folder).as_deref(), Some("[][]"));
}

#[test]
fn stale_legacy_variables_are_not_inherited() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Write-Result \"[$env:STALE_REASON][$env:STALE_ARG_OLD][$env:STALE_KEEP]\"\n",
    );
    let launch = captured()
        .legacy_env("STALE")
        .unwrap()
        .env("STALE_REASON", "old reason")
        .env("STALE_ARG_OLD", "old arg")
        .env("STALE_KEEP", "kept");
    assert_eq!(execute(&folder, &launch).exit, 0);
    assert_eq!(text(&folder).as_deref(), Some("[][][kept]"));
}

#[test]
fn extra_variables_and_standard_input_reach_the_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "$given = [Console]::In.ReadToEnd()\nWrite-Result \"$env:EXTRA_ONE|$given\"\n",
    );
    let launch = captured()
        .env("EXTRA_ONE", "first")
        .stdin(b"from stdin".to_vec());
    assert_eq!(execute(&folder, &launch).exit, 0);
    assert_eq!(text(&folder).as_deref(), Some("first|from stdin"));
}

#[test]
fn output_can_go_to_the_log() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Detail 'to the log'\n[Console]::Error.WriteLine('an error line')\n",
    );
    let ran = execute(&folder, &Launch::new().output(Output::Log));
    assert_eq!(ran.exit, 0);
    assert!(ran.stdout.is_none() && ran.stderr.is_none());
    let log = std::fs::read_to_string(folder.output_path()).unwrap();
    assert!(
        log.contains("to the log") && log.contains("an error line"),
        "{log}"
    );
}

#[test]
fn output_can_be_discarded() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(tmp.path(), input(), "Detail 'gone'\n");
    let ran = execute(&folder, &Launch::new().output(Output::Discard));
    assert_eq!(ran.exit, 0);
    assert!(ran.stdout.is_none());
    assert!(!folder.output_path().exists());
}

#[test]
fn stderr_is_caught_apart_from_stdout() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(
        tmp.path(),
        input(),
        "Write-Host 'out'\n[Console]::Error.WriteLine('err')\n",
    );
    let ran = execute(&folder, &captured());
    assert!(ran.stdout.as_deref().unwrap().contains("out"));
    assert!(ran.stderr.as_deref().unwrap().contains("err"));
    assert!(!ran.stdout.as_deref().unwrap().contains("err"));
}

#[test]
fn the_host_may_adjust_the_command_before_it_starts() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(tmp.path(), input(), "Write-Result $env:ADDED_BY_HOST\n");
    let called = Arc::new(AtomicBool::new(false));
    let seen = Arc::clone(&called);
    let launch = captured().configure(move |c| {
        seen.store(true, Ordering::SeqCst);
        c.env("ADDED_BY_HOST", "yes");
    });
    assert_eq!(execute(&folder, &launch).exit, 0);
    assert!(called.load(Ordering::SeqCst));
    assert_eq!(text(&folder).as_deref(), Some("yes"));
}

#[test]
fn no_powershell_is_reported_and_nothing_runs() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(tmp.path(), input(), "Write-Result 'ran'\n");
    let launch = captured().pwsh(tmp.path().join("no-such-pwsh"));
    let run_file = folder.read().unwrap();
    assert!(matches!(
        run(&folder, &run_file, &launch),
        Err(HookError::NoPwsh { .. })
    ));
    let ran = execute(&folder, &launch);
    assert_eq!(ran.exit, EXIT_NO_PWSH);
    assert_eq!(EXIT_NO_PWSH, 127);
    assert_eq!(folder.read_exit().unwrap(), Some(127));
    assert!(text(&folder).unwrap().contains("PowerShell 7"));
}

#[test]
fn a_missing_module_is_reported_and_the_hook_does_not_run() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("run"));
    let module = Module::Installed {
        min_version: "999.0.0".into(),
    };
    folder
        .prepare(&Plan::new(
            input(),
            "hook.ps1",
            Body::Inline("Write-Result 'ran'\n".into()),
            module,
        ))
        .unwrap();
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, EXIT_NO_MODULE);
    assert_eq!(EXIT_NO_MODULE, 126);
    let t = text(&folder).unwrap();
    assert!(
        t.contains("Ignition.Hooks") && t.contains("999.0.0") && t.contains("Nothing ran"),
        "{t}"
    );
    assert!(ran.stderr.unwrap().contains("Ignition.Hooks"));
}

#[test]
fn run_leaves_the_exit_to_the_host() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = prepared(tmp.path(), input(), "exit 2\n");
    let run_file = folder.read().unwrap();
    let ran = run(&folder, &run_file, &captured()).unwrap();
    assert_eq!(ran.exit, 2);
    assert!(
        folder.read_exit().unwrap().is_none(),
        "run doesn't write exit.json; execute does"
    );
}

#[test]
fn a_missing_module_says_what_the_host_says_to_do() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("run"));
    let mut plan = Plan::new(
        input(),
        "hook.ps1",
        Body::Inline("Write-Result 'ran'\n".into()),
        Module::at(&tmp.path().join("nothing-installed-here")),
    );
    plan.remedy = Some("Reinstall the host, then run it again.".into());
    folder.prepare(&plan).unwrap();
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, EXIT_NO_MODULE);
    let t = text(&folder).unwrap();
    assert!(
        t.contains("Nothing ran. Reinstall the host, then run it again."),
        "{t}"
    );
    assert!(
        ran.stderr
            .unwrap()
            .contains("Reinstall the host, then run it again.")
    );
}

#[test]
fn a_hook_calls_the_hosts_library_which_calls_the_module() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = RunFolder::new(tmp.path().join("run"));
    let mut plan = Plan::new(
        input(),
        "hook.ps1",
        Body::Inline("Write-Greeting 'box-1'\n".into()),
        Module::bundled(),
    );
    plan.library =
        Some("function Write-Greeting([string]$to) { Step \"Greeting $to\"; Write-Result \"hello $to\" }".into());
    folder.prepare(&plan).unwrap();
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 0, "{ran:?}");
    assert_eq!(text(&folder).as_deref(), Some("hello box-1"));
    assert!(ran.stdout.unwrap().contains("Greeting box-1"));
}

#[test]
fn a_dot_sourced_hook_calls_the_hosts_library_too() {
    let tmp = tempfile::tempdir().unwrap();
    let hook = tmp.path().join("mine.ps1");
    std::fs::write(
        &hook,
        "Write-Greeting 'box-2'\nStop-Hook 'stopped after greeting' 4\n",
    )
    .unwrap();
    let folder = RunFolder::new(tmp.path().join("run"));
    let mut plan = Plan::new(
        input(),
        "hook.ps1",
        Body::DotSource(hook),
        Module::bundled(),
    );
    plan.library = Some("function Write-Greeting([string]$to) { Detail \"hello $to\" }".into());
    folder.prepare(&plan).unwrap();
    let ran = execute(&folder, &captured());
    assert_eq!(ran.exit, 4, "{ran:?}");
    assert!(ran.stdout.unwrap().contains("hello box-2"));
    assert_eq!(text(&folder).as_deref(), Some("stopped after greeting"));
}

/// The child half of the next test: run only when the parent starts this
/// test binary with `IGNITION_HOOK_TEST_CHILD` naming a folder, its own
/// standard input a pipe the parent writes. A hook launched with
/// `inherit_stdin` reads that pipe, as a hook in a terminal reads what the
/// person types.
#[test]
fn child_runs_a_hook_with_its_own_standard_input() {
    let Some(dir) = std::env::var_os("IGNITION_HOOK_TEST_CHILD") else {
        return;
    };
    let folder = prepared(
        Path::new(&dir),
        input(),
        "$typed = [Console]::In.ReadLine()\nWrite-Result \"typed: $typed\"\n",
    );
    let ran = execute(&folder, &captured().inherit_stdin());
    assert_eq!(ran.exit, 0, "{ran:?}");
}

#[test]
fn an_inherited_standard_input_reaches_the_hook() {
    use std::io::Write as _;
    let tmp = tempfile::tempdir().unwrap();
    let mut child = std::process::Command::new(std::env::current_exe().unwrap())
        .args([
            "--exact",
            "child_runs_a_hook_with_its_own_standard_input",
            "--test-threads=1",
        ])
        .env("IGNITION_HOOK_TEST_CHILD", tmp.path())
        .stdin(std::process::Stdio::piped())
        .stdout(std::process::Stdio::piped())
        .stderr(std::process::Stdio::piped())
        .spawn()
        .unwrap();
    child
        .stdin
        .take()
        .unwrap()
        .write_all(b"the words he typed\n")
        .unwrap();
    let out = child.wait_with_output().unwrap();
    assert!(
        out.status.success(),
        "{}{}",
        String::from_utf8_lossy(&out.stdout),
        String::from_utf8_lossy(&out.stderr)
    );
    let folder = RunFolder::new(tmp.path().join("run"));
    assert_eq!(text(&folder).as_deref(), Some("typed: the words he typed"));
}

#[test]
fn standard_input_is_empty_unless_given_and_the_last_choice_wins() {
    let tmp = tempfile::tempdir().unwrap();
    let body = "$given = [Console]::In.ReadToEnd()\nWrite-Result \"[$given]\"\n";
    let folder = prepared(tmp.path(), input(), body);
    assert_eq!(execute(&folder, &captured()).exit, 0);
    assert_eq!(text(&folder).as_deref(), Some("[]"));
    let launch = captured().inherit_stdin().stdin(b"bytes".to_vec());
    assert!(format!("{launch:?}").contains("5 bytes"), "{launch:?}");
    assert_eq!(execute(&folder, &launch).exit, 0);
    assert_eq!(text(&folder).as_deref(), Some("[bytes]"));
    let launch = captured().stdin(b"secret".to_vec()).inherit_stdin();
    assert!(format!("{launch:?}").contains("inherited"), "{launch:?}");
    assert!(!format!("{launch:?}").contains("secret"));
}
