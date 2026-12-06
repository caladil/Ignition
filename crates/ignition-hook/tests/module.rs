//! The PowerShell module, `Ignition.Hooks`, run for real under `pwsh`: each
//! function's exact output, the result it writes, and how it installs. These
//! tests need `pwsh` on the PATH and fail, saying so, without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use ignition_hook::{
    HookResult, MODULE_MANIFEST, MODULE_NAME, MODULE_SCRIPT, MODULE_VERSION, Module, ResultRead,
    install_module, user_module_root,
};

const VIOLET: &str = "\x1b[38;2;196;110;224m";
const GREEN: &str = "\x1b[38;2;95;207;156m";
const RED: &str = "\x1b[38;2;239;138;134m";
const DIM: &str = "\x1b[38;2;150;150;160m";
const BOLD: &str = "\x1b[1m";
const RESET: &str = "\x1b[0m";

struct Ran {
    code: i32,
    out: String,
    err: String,
    result: Option<String>,
}

fn psd1() -> PathBuf {
    let Module::Path(p) = Module::bundled() else {
        panic!("a path")
    };
    p
}

fn quoted(p: &Path) -> String {
    format!("'{}'", p.display().to_string().replace('\'', "''"))
}

/// Run `body` after importing the module, as a run script would, with an
/// arguments document when `with_input` is set, and these variables.
fn ps(body: &str, with_input: bool, env: &[(&str, &str)]) -> Ran {
    let tmp = tempfile::tempdir().unwrap();
    let script = tmp.path().join("t.ps1");
    std::fs::write(
        &script,
        format!(
            "$ErrorActionPreference = 'Stop'\nImport-Module -Name {} -ErrorAction Stop\n{body}\n",
            quoted(&psd1())
        ),
    )
    .unwrap();
    let result = tmp.path().join("result.json");
    let mut c = Command::new("pwsh");
    c.args(["-NoLogo", "-NoProfile", "-NonInteractive", "-File"])
        .arg(&script)
        .current_dir(tmp.path());
    c.env_remove("IGNITION_HOOK_INPUT");
    if with_input {
        let doc = serde_json::json!({
            "contract": 1, "run": "R-9", "hook": "sample", "label": "Sample", "says": "Samples.",
            "agent": "A test", "args": {"machine": "box-1", "empty": ""}, "result": result.display().to_string()
        });
        let input = tmp.path().join("input.json");
        std::fs::write(&input, doc.to_string()).unwrap();
        c.env("IGNITION_HOOK_INPUT", &input);
    }
    for (k, v) in env {
        c.env(k, v);
    }
    let out = c
        .output()
        .expect("pwsh (PowerShell 7) must be on the PATH for these tests");
    Ran {
        code: out.status.code().unwrap_or(-1),
        out: String::from_utf8_lossy(&out.stdout).replace("\r\n", "\n"),
        err: String::from_utf8_lossy(&out.stderr).replace("\r\n", "\n"),
        result: std::fs::read(&result).ok().map(|b| {
            assert!(
                !b.starts_with(&[0xef, 0xbb, 0xbf]),
                "the result has no byte-order mark"
            );
            String::from_utf8(b).unwrap()
        }),
    }
}

fn parsed(raw: &str) -> HookResult {
    match ResultRead::parse(Some(raw)) {
        ResultRead::Valid(r) => r,
        other => panic!("{raw}: {other:?}"),
    }
}

// ── The look ───────────────────────────────────────────────────────────────

#[test]
fn step_detail_and_done_print_exactly_their_lines() {
    let r = ps(
        "Step 'Doing it'\nDetail 'a tool said'\nDone 'Did it'",
        false,
        &[],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(
        r.out,
        format!(
            "\n  {VIOLET}›{RESET} {BOLD}Doing it{RESET}\n    {DIM}a tool said{RESET}\n  {GREEN}✓{RESET} Did it\n"
        )
    );
}

#[test]
fn stop_hook_prints_writes_the_result_and_exits_1() {
    let r = ps("Stop-Hook 'It went wrong.'\nDone 'never'", true, &[]);
    assert_eq!(r.code, 1);
    assert_eq!(r.out, format!("\n  {RED}✗{RESET} It went wrong.\n"));
    assert_eq!(
        r.result.as_deref().map(str::trim_end),
        Some(r#"{"text":"It went wrong."}"#)
    );
}

#[test]
fn stop_hook_takes_an_exit_code() {
    let r = ps("Stop-Hook 'Not paired.' 3", true, &[]);
    assert_eq!(r.code, 3);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("Not paired.")
    );
}

#[test]
fn stop_hook_without_a_runner_still_stops() {
    let r = ps("Stop-Hook 'alone' 4", false, &[]);
    assert_eq!(r.code, 4);
    assert!(r.result.is_none());
}

#[test]
fn invoke_quiet_shows_a_commands_output_as_detail_and_returns_its_exit_code() {
    let r = ps(
        "$c = Invoke-Quiet { if ($IsWindows) { cmd /c 'echo one& echo two 1>&2& exit /b 3' } else { sh -c 'echo one; echo two 1>&2; exit 3' } }\nWrite-Host \"code=$c\"",
        false,
        &[],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    // Standard output and error are two pipes, so their lines may arrive in
    // either order; each is detail all the same.
    let mut lines: Vec<String> = r
        .out
        .lines()
        .map(|l| l.replace(&format!(" {RESET}"), RESET))
        .collect();
    assert_eq!(lines.pop().as_deref(), Some("code=3"));
    lines.sort();
    assert_eq!(
        lines,
        [
            format!("    {DIM}one{RESET}"),
            format!("    {DIM}two{RESET}")
        ]
    );
}

#[test]
fn importing_forces_ansi_colour_and_utf8() {
    let r = ps(
        "Write-Host \"$($PSStyle.OutputRendering)|$([Console]::OutputEncoding.WebName)\"",
        false,
        &[],
    );
    assert_eq!(r.out.trim_end(), "Ansi|utf-8");
}

#[test]
fn the_colours_are_there_for_hooks_that_use_them() {
    let r = ps(
        "Write-Host \"[$Violet][$Green][$Red][$Dim][$Bold][$Reset][$([int][char]$Esc)]\"",
        false,
        &[],
    );
    assert_eq!(
        r.out.trim_end(),
        format!("[{VIOLET}][{GREEN}][{RED}][{DIM}][{BOLD}][{RESET}][27]")
    );
}

#[test]
fn the_module_exports_exactly_its_functions() {
    let r = ps(
        "(Get-Command -Module Ignition.Hooks | Sort-Object Name | ForEach-Object Name) -join ','",
        false,
        &[],
    );
    assert_eq!(
        r.out.trim_end(),
        "Detail,Done,Find-Tool,Get-HookArgument,Get-HookInput,Invoke-JsonCommand,Invoke-Quiet,Step,Stop-Hook,Write-Result"
    );
}

#[test]
fn a_failing_command_inside_a_function_stops_the_hook() {
    // The module stops on errors as the script does, so a result it can't
    // write fails the run rather than passing silently.
    let tmp = tempfile::tempdir().unwrap();
    let dir = tmp.path().display().to_string();
    let r = ps(
        &format!(
            "$in = Get-HookInput\n$in.result = '{}'\nWrite-Result 'x'\nDone 'after'",
            dir.replace('\'', "''")
        ),
        true,
        &[],
    );
    assert_eq!(r.code, 1, "{}", r.out);
    assert!(!r.out.contains("after"));
}

// ── The arguments ──────────────────────────────────────────────────────────

#[test]
fn the_arguments_come_from_one_document() {
    let r = ps(
        "$in = Get-HookInput\nWrite-Host \"$($in.run)|$($in.hook)|$(Get-HookArgument machine)|[$(Get-HookArgument empty)]|$($null -eq (Get-HookArgument nope))\"",
        true,
        &[],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert_eq!(r.out.trim_end(), "R-9|sample|box-1|[]|True");
}

#[test]
fn without_a_runner_there_is_no_document() {
    let r = ps(
        "Write-Host \"$($null -eq (Get-HookInput))|$($null -eq (Get-HookArgument machine))\"",
        false,
        &[],
    );
    assert_eq!(r.out.trim_end(), "True|True");
}

#[test]
fn a_document_that_cannot_be_read_stops_the_hook() {
    let tmp = tempfile::tempdir().unwrap();
    let bad = tmp.path().join("input.json");
    std::fs::write(&bad, "{not json").unwrap();
    let r = ps(
        "Get-HookInput | Out-Null\nDone 'after'",
        false,
        &[("IGNITION_HOOK_INPUT", &bad.display().to_string())],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("can't be read"), "{}", r.err);
    std::fs::write(&bad, "[1,2]").unwrap();
    let r = ps(
        "Get-HookInput | Out-Null",
        false,
        &[("IGNITION_HOOK_INPUT", &bad.display().to_string())],
    );
    assert_eq!(r.code, 1);
    assert!(r.err.contains("isn't one"), "{}", r.err);
}

// ── The result ─────────────────────────────────────────────────────────────

#[test]
fn write_result_with_text_writes_exactly_one_text_field() {
    let r = ps("Write-Result 'x \"quoted\" ✓ and ''single'''", true, &[]);
    let raw = r.result.unwrap();
    assert_eq!(raw.trim_end(), r#"{"text":"x \"quoted\" ✓ and 'single'"}"#);
    assert!(
        raw.ends_with('\n'),
        "Set-Content ends the file with a newline"
    );
}

#[test]
fn write_result_with_nothing_writes_an_empty_text() {
    let r = ps("Write-Result", true, &[]);
    assert_eq!(r.result.unwrap().trim_end(), r#"{"text":""}"#);
}

#[test]
fn write_result_without_a_runner_writes_nothing() {
    let r = ps("Write-Result 'x'\nDone 'fine'", false, &[]);
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.result.is_none());
}

#[test]
fn write_result_carries_every_field_of_the_result() {
    let r = ps(
        "Write-Result 'done' -Data @{ n = 1; list = @(1, 2); deep = @{ a = @{ b = @{ c = 'd' } } } } -FollowUp 'Only one step' -ThenAsks ([ordered]@{ title = 'Did it work?'; options = @(@('yes', 'Yes'), @('no', 'No, see my note')); recommended = 'yes'; notes = $false }) -State @{ lit = $true }",
        true,
        &[],
    );
    assert_eq!(r.code, 0, "{}", r.err);
    let raw = r.result.unwrap();
    let res = parsed(&raw);
    assert_eq!(res.text.as_deref(), Some("done"));
    let data = res.data.unwrap();
    assert_eq!(data["n"], 1);
    assert_eq!(data["list"], serde_json::json!([1, 2]));
    assert_eq!(
        data["deep"]["a"]["b"]["c"], "d",
        "deep data isn't cut short"
    );
    assert_eq!(
        res.follow_up,
        ["Only one step"],
        "a single step stays a list"
    );
    let q = res.then_asks.unwrap();
    assert_eq!(q.title, "Did it work?");
    assert_eq!(
        q.options,
        [
            ("yes".to_string(), "Yes".to_string()),
            ("no".to_string(), "No, see my note".to_string())
        ]
    );
    assert_eq!(q.recommended.as_deref(), Some("yes"));
    assert!(!q.notes);
    q.check().unwrap();
    assert_eq!(res.state.unwrap()["lit"], true);
}

#[test]
fn write_result_keeps_a_single_option_a_pair() {
    let r = ps(
        "Write-Result -ThenAsks @{ title = 't'; options = @(, @('only', 'Only')) }",
        true,
        &[],
    );
    let res = parsed(&r.result.unwrap());
    assert_eq!(
        res.then_asks.unwrap().options,
        [("only".to_string(), "Only".to_string())]
    );
    assert!(
        res.text.is_none(),
        "text is left out when not given alongside other fields"
    );
}

#[test]
fn write_result_follow_up_alone() {
    let r = ps("Write-Result -FollowUp 'a', 'b'", true, &[]);
    assert_eq!(r.result.unwrap().trim_end(), r#"{"follow_up":["a","b"]}"#);
}

// ── Tools ──────────────────────────────────────────────────────────────────

#[test]
fn find_tool_finds_a_tool_on_the_path_and_nothing_when_it_is_nowhere() {
    let r = ps(
        "Write-Host \"$((Find-Tool pwsh) -ne $null)|$($null -eq (Find-Tool 'no-such-tool-anywhere-x'))\"",
        false,
        &[],
    );
    assert_eq!(r.out.trim_end(), "True|True");
}

#[test]
fn find_tool_looks_in_cargos_folder_under_home() {
    let tmp = tempfile::tempdir().unwrap();
    let bin = tmp.path().join(".cargo").join("bin");
    std::fs::create_dir_all(&bin).unwrap();
    let name = "only-in-cargo-bin-x";
    std::fs::write(bin.join(name), "").unwrap();
    let home = tmp.path().display().to_string();
    let var = if cfg!(windows) { "USERPROFILE" } else { "HOME" };
    let r = ps(
        &format!("Write-Host (Find-Tool '{name}')"),
        false,
        &[(var, &home)],
    );
    assert_eq!(PathBuf::from(r.out.trim_end()), bin.join(name), "{}", r.err);
}

// ── Invoke-JsonCommand ─────────────────────────────────────────────────────

/// A stand-in tool that prints `out` on stdout and `err` on stderr and exits
/// with `code`.
fn stand_in(dir: &Path, out: &str, err: &str, code: i32) -> PathBuf {
    std::fs::write(dir.join("out.txt"), out).unwrap();
    std::fs::write(dir.join("err.txt"), err).unwrap();
    if cfg!(windows) {
        let tool = dir.join("stand.cmd");
        std::fs::write(&tool, format!("@echo off\r\ntype \"%~dp0out.txt\"\r\ntype \"%~dp0err.txt\" 1>&2\r\nexit /b {code}\r\n")).unwrap();
        tool
    } else {
        let tool = dir.join("stand");
        std::fs::write(&tool, format!("#!/bin/sh\nd=$(dirname \"$0\")\ncat \"$d/out.txt\"\ncat \"$d/err.txt\" >&2\nexit {code}\n")).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt as _;
            std::fs::set_permissions(&tool, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        tool
    }
}

fn json_command(out: &str, err: &str, code: i32, call: &str) -> Ran {
    let tmp = tempfile::tempdir().unwrap();
    let tool = stand_in(tmp.path(), out, err, code);
    ps(&format!("$tool = {}\n{call}", quoted(&tool)), true, &[])
}

#[test]
fn a_json_command_answers_with_objects_and_its_stderr_as_detail() {
    let r = json_command(
        r#"{"packages":[{"name":"app","version":"1.0"}]}"#,
        "a note on stderr\n",
        0,
        "$doc = Invoke-JsonCommand $tool 'overview', '-m', 'box-1', '--format', 'json'\nWrite-Host \"name=$($doc.packages[0].name)\"",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    let lines: Vec<&str> = r.out.lines().map(str::trim_end).collect();
    assert_eq!(lines[0], format!("    {DIM}a note on stderr{RESET}"));
    assert_eq!(lines[1], "name=app");
}

#[test]
fn a_failing_json_command_stops_by_axis_exit_codes() {
    for (code, kind) in [
        (1, "failed"),
        (2, "refused its arguments"),
        (3, "found nothing by that name"),
        (4, "was refused permission"),
        (5, "couldn't reach what it needed"),
        (9, "failed"),
    ] {
        let r = json_command(
            "",
            "why it failed\n",
            code,
            "Invoke-JsonCommand $tool 'overview', '-m', 'box-1' -Unchanged 'nothing was changed'",
        );
        assert_eq!(r.code, 1, "exit {code}");
        let text = parsed(r.result.as_deref().unwrap()).text.unwrap();
        let name = if cfg!(windows) { "stand.cmd" } else { "stand" };
        assert_eq!(
            text,
            format!(
                "`{name} overview -m box-1` {kind} (exit {code}), so nothing was changed. Its lines above say why."
            )
        );
        assert!(
            r.out.contains("why it failed"),
            "the tool's own lines are shown first"
        );
    }
}

#[test]
fn a_failing_json_command_says_what_the_hook_asked_it_to() {
    let call = "Invoke-JsonCommand $tool overview -OnExit @{ 3 = 'No such machine, so nothing changed.' } -Failed 'It failed (exit {exit}), so nothing changed.'";
    let r = json_command("", "", 3, call);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("No such machine, so nothing changed.")
    );
    let r = json_command("", "", 7, call);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("It failed (exit 7), so nothing changed.")
    );
}

#[test]
fn an_answer_that_is_not_json_or_not_accepted_stops_the_hook() {
    let r = json_command(
        "plain words",
        "",
        0,
        "Invoke-JsonCommand $tool overview -Unchanged 'nothing was changed'",
    );
    assert_eq!(r.code, 1);
    let name = if cfg!(windows) { "stand.cmd" } else { "stand" };
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.unwrap(),
        format!(
            "`{name} overview` answered with something that isn't JSON, so nothing was changed."
        )
    );
    let call = "Invoke-JsonCommand $tool overview -Accept { $null -ne $_.packages } -NotJson 'Not an overview.'";
    let r = json_command(r#"{"other":1}"#, "", 0, call);
    assert_eq!(r.code, 1);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("Not an overview.")
    );
    let r = json_command(
        r#"{"packages":[]}"#,
        "",
        0,
        &format!("{call}\nDone 'accepted'"),
    );
    assert_eq!(r.code, 0, "{}", r.err);
    assert!(r.out.contains("accepted"));
}

#[test]
fn a_json_command_that_is_not_installed_stops_the_hook() {
    let r = ps(
        "Invoke-JsonCommand no-such-tool-anywhere-x list -Unchanged 'nothing was changed'",
        true,
        &[],
    );
    assert_eq!(r.code, 1);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("no-such-tool-anywhere-x isn't installed on this computer, so nothing was changed.")
    );
    let r = ps(
        "Invoke-JsonCommand no-such-tool-anywhere-x list -NotFound 'Install it first.'",
        true,
        &[],
    );
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("Install it first.")
    );
}

// ── The module's files, its version and its install ────────────────────────

#[test]
fn the_module_is_versioned_with_the_workspace() {
    assert_eq!(MODULE_NAME, "Ignition.Hooks");
    assert_eq!(MODULE_VERSION, env!("CARGO_PKG_VERSION"));
    assert!(
        MODULE_MANIFEST.contains(&format!("ModuleVersion        = '{MODULE_VERSION}'")),
        "the manifest's ModuleVersion is the workspace's"
    );
    let r = ps("(Get-Module Ignition.Hooks).Version.ToString()", false, &[]);
    assert_eq!(r.out.trim_end(), MODULE_VERSION);
}

#[test]
fn the_embedded_files_are_the_bundled_ones() {
    let dir = psd1().parent().unwrap().to_path_buf();
    assert_eq!(
        std::fs::read_to_string(dir.join("Ignition.Hooks.psd1")).unwrap(),
        MODULE_MANIFEST
    );
    assert_eq!(
        std::fs::read_to_string(dir.join("Ignition.Hooks.psm1")).unwrap(),
        MODULE_SCRIPT
    );
}

#[test]
fn the_manifest_lists_every_function_the_script_exports() {
    let r = ps(
        "$m = Import-PowerShellDataFile -LiteralPath (Get-Module Ignition.Hooks).Path.Replace('.psm1', '.psd1')\n($m.FunctionsToExport | Sort-Object) -join ','",
        false,
        &[],
    );
    assert_eq!(
        r.out.trim_end(),
        "Detail,Done,Find-Tool,Get-HookArgument,Get-HookInput,Invoke-JsonCommand,Invoke-Quiet,Step,Stop-Hook,Write-Result"
    );
}

#[test]
fn install_puts_the_module_where_import_module_finds_it_by_version() {
    let tmp = tempfile::tempdir().unwrap();
    let root = tmp.path().join("Modules");
    let at = install_module(&root).unwrap();
    assert_eq!(at, root.join(MODULE_NAME).join(MODULE_VERSION));
    assert_eq!(
        std::fs::read_to_string(at.join("Ignition.Hooks.psd1")).unwrap(),
        MODULE_MANIFEST
    );
    assert_eq!(
        std::fs::read_to_string(at.join("Ignition.Hooks.psm1")).unwrap(),
        MODULE_SCRIPT
    );
    // Installing again replaces it, whatever was there.
    std::fs::write(at.join("Ignition.Hooks.psm1"), "broken").unwrap();
    std::fs::write(at.join("stray.txt"), "left over").unwrap();
    install_module(&root).unwrap();
    assert_eq!(
        std::fs::read_to_string(at.join("Ignition.Hooks.psm1")).unwrap(),
        MODULE_SCRIPT
    );
    assert!(!at.join("stray.txt").exists());

    let sep = if cfg!(windows) { ";" } else { ":" };
    let path = format!(
        "{}{sep}{}",
        root.display(),
        std::env::var("PSModulePath").unwrap_or_default()
    );
    let out = Command::new("pwsh")
        .args(["-NoLogo", "-NoProfile", "-NonInteractive", "-Command"])
        .arg(format!("Import-Module -Name Ignition.Hooks -MinimumVersion '{MODULE_VERSION}' -ErrorAction Stop; (Get-Module Ignition.Hooks).ModuleBase"))
        .env("PSModulePath", path)
        .output()
        .unwrap();
    assert!(
        out.status.success(),
        "{}",
        String::from_utf8_lossy(&out.stderr)
    );
    let base = PathBuf::from(String::from_utf8_lossy(&out.stdout).trim());
    assert_eq!(
        std::fs::canonicalize(base).unwrap(),
        std::fs::canonicalize(&at).unwrap()
    );
}

#[test]
fn the_users_module_folder_is_on_powershells_own_path() {
    let root = user_module_root(Path::new("pwsh")).unwrap();
    assert!(root.is_absolute());
    assert!(
        root.ends_with(
            Path::new(if cfg!(windows) {
                "PowerShell"
            } else {
                "powershell"
            })
            .join("Modules")
        ),
        "{}",
        root.display()
    );
    let out = Command::new("pwsh")
        .args([
            "-NoLogo",
            "-NoProfile",
            "-NonInteractive",
            "-Command",
            "$env:PSModulePath",
        ])
        .env_remove("PSModulePath")
        .output()
        .unwrap();
    let path = String::from_utf8_lossy(&out.stdout);
    let sep = if cfg!(windows) { ';' } else { ':' };
    assert!(
        path.trim().split(sep).any(|p| Path::new(p) == root),
        "{} isn't on {path}",
        root.display()
    );
    assert!(user_module_root(&std::env::temp_dir().join("no-such-pwsh")).is_err());
}

// ── Invoke-JsonCommand -DocumentOnFailure ──────────────────────────────────

/// A command that changed something and then failed prints its document
/// beside exit 1; with the switch the hook reads it, and $LASTEXITCODE says
/// it failed.
#[test]
fn a_document_beside_exit_1_is_returned_with_the_switch() {
    let r = json_command(
        r#"{"backups":[{"app":"a","kept":false}]}"#,
        "error[backup-failed]: 1 of 1 backups failed\n",
        1,
        "$doc = Invoke-JsonCommand $tool backup -DocumentOnFailure -Accept { $null -ne $_.backups }\nWrite-Result \"kept=$($doc.backups[0].kept) exit=$LASTEXITCODE\"",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("kept=False exit=1")
    );
    assert!(
        r.out.contains("1 of 1 backups failed"),
        "its stderr is shown as detail: {}",
        r.out
    );
}

#[test]
fn a_document_beside_exit_0_leaves_lastexitcode_0() {
    let r = json_command(
        r#"{"n":1}"#,
        "",
        0,
        "$doc = Invoke-JsonCommand $tool show -DocumentOnFailure\nWrite-Result \"n=$($doc.n) exit=$LASTEXITCODE\"",
    );
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("n=1 exit=0")
    );
}

#[test]
fn without_the_switch_a_document_beside_exit_1_still_stops_the_hook() {
    let r = json_command(
        r#"{"backups":[]}"#,
        "",
        1,
        "Invoke-JsonCommand $tool backup -Failed 'It failed (exit {exit}).'\nWrite-Result 'never'",
    );
    assert_eq!(r.code, 1);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("It failed (exit 1).")
    );
}

#[test]
fn with_the_switch_exit_1_without_an_accepted_document_stops_as_a_failure() {
    for out in ["", "plain words", r#"{"other":1}"#] {
        let r = json_command(
            out,
            "",
            1,
            "Invoke-JsonCommand $tool backup -DocumentOnFailure -Accept { $null -ne $_.backups } -Failed 'It failed (exit {exit}).' -NotJson 'Not JSON.'\nWrite-Result 'never'",
        );
        assert_eq!(r.code, 1, "{out:?}");
        assert_eq!(
            parsed(r.result.as_deref().unwrap()).text.as_deref(),
            Some("It failed (exit 1)."),
            "{out:?}: a failure, never taken for an answer"
        );
    }
}

/// AXI's codes 2 to 5 are refusals before anything changed: a document
/// beside one is never read.
#[test]
fn with_the_switch_any_other_exit_code_still_stops_the_hook() {
    for code in [2, 3, 4, 5, 9] {
        let r = json_command(
            r#"{"backups":[]}"#,
            "",
            code,
            "Invoke-JsonCommand $tool backup -DocumentOnFailure -OnExit @{ 3 = 'No such machine.' } -Failed 'It failed (exit {exit}).'\nWrite-Result 'never'",
        );
        assert_eq!(r.code, 1, "exit {code}");
        let want = if code == 3 {
            "No such machine.".to_string()
        } else {
            format!("It failed (exit {code}).")
        };
        assert_eq!(
            parsed(r.result.as_deref().unwrap()).text.as_deref(),
            Some(want.as_str()),
            "exit {code}"
        );
    }
}

/// A host's wrapper passes an -Accept that reads its own parameters, made a
/// closure so the module can run it.
#[test]
fn an_accept_closure_sees_the_callers_variables() {
    let r = json_command(
        r#"{"back":true}"#,
        "",
        1,
        "function Get-It([string]$Has) { Invoke-JsonCommand $tool reboot -DocumentOnFailure -Accept { $null -ne $_.PSObject.Properties[$Has] }.GetNewClosure() }\n$doc = Get-It 'back'\nWrite-Result \"back=$($doc.back)\"",
    );
    assert_eq!(r.code, 0, "{}{}", r.out, r.err);
    assert_eq!(
        parsed(r.result.as_deref().unwrap()).text.as_deref(),
        Some("back=True")
    );
}
