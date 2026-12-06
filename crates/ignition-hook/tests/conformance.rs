//! The conformance suite on this crate's own copy of the module, and the
//! schema held against the serde types: a document the schema takes is one
//! the crate reads, and one the crate refuses the schema refuses too.
//! The suite needs `pwsh` on the PATH and fails, saying so, without it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ignition_hook::conformance::{Document, Suite, run_samples, samples, validate};
use ignition_hook::{ExitFile, Input, ResultRead, SCHEMA, ThenAsks};
use serde_json::{Value, json};

#[test]
fn every_sample_conforms_on_the_bundled_module() {
    let scratch = tempfile::tempdir().unwrap();
    let failures = run_samples(&Suite::bundled(), scratch.path());
    assert!(failures.is_empty(), "\n{}", failures.join("\n\n"));
}

/// A host composes its own library between the module and each hook; the
/// suite runs the samples the same way.
#[test]
fn every_sample_conforms_with_a_hosts_library_and_a_module_it_installed() {
    let scratch = tempfile::tempdir().unwrap();
    let root = scratch.path().join("modules");
    ignition_hook::install_module(&root).unwrap();
    let suite = Suite::at(&root).with_library(
        "function Get-Twice([int]$n) { 2 * $n }
$script:HostReady = $true
",
    );
    let failures = run_samples(&suite, &scratch.path().join("runs"));
    assert!(
        failures.is_empty(),
        "
{}",
        failures.join(
            "

"
        )
    );
}

#[test]
fn the_suite_notices_a_library_that_breaks_the_modules_functions() {
    let scratch = tempfile::tempdir().unwrap();
    let suite = Suite::bundled().with_library(
        "function Write-Result { }
",
    );
    let failures = run_samples(&suite, scratch.path());
    assert!(
        failures
            .iter()
            .any(|f| f.starts_with("text:") && f.contains("no result")),
        "{failures:#?}"
    );
}

#[test]
fn the_suite_notices_a_sample_that_does_not_do_what_it_must() {
    let scratch = tempfile::tempdir().unwrap();
    let mut s = samples().into_iter().find(|s| s.name == "text").unwrap();
    s.body = "Write-Result 'something else'\nexit 2\n".into();
    let failures = ignition_hook::conformance::run_sample(&Suite::bundled(), &s, scratch.path());
    assert_eq!(failures.len(), 2, "{failures:#?}");
    assert!(failures[0].contains("exited 2"));
    assert!(failures[1].contains("something else"));
}

#[test]
fn the_suite_notices_a_result_that_breaks_the_schema() {
    let scratch = tempfile::tempdir().unwrap();
    let mut s = samples().into_iter().find(|s| s.name == "text").unwrap();
    s.body = "Set-Content -LiteralPath (Get-HookInput).result -Value '{\"text\":\"x\",\"colour\":\"red\"}'\n".into();
    let failures = ignition_hook::conformance::run_sample(&Suite::bundled(), &s, scratch.path());
    assert!(
        failures
            .iter()
            .any(|f| f.contains("isn't valid") && f.contains("colour")),
        "{failures:#?}"
    );
}

#[test]
fn the_samples_have_distinct_valid_names() {
    let all = samples();
    assert!(all.len() >= 12);
    let mut names: Vec<&str> = all.iter().map(|s| s.name).collect();
    names.sort_unstable();
    names.dedup();
    assert_eq!(names.len(), all.len());
}

#[test]
fn the_schema_is_draft_2020_12_and_names_every_document() {
    let s: Value = serde_json::from_str(SCHEMA).unwrap();
    assert_eq!(s["$schema"], "https://json-schema.org/draft/2020-12/schema");
    for def in ["input", "run", "result", "then_asks", "exit"] {
        assert!(s["$defs"][def].is_object(), "{def}");
    }
}

// ── The schema against the types ───────────────────────────────────────────

fn abs(name: &str) -> String {
    std::env::temp_dir().join(name).display().to_string()
}

fn good_input() -> Value {
    json!({
        "contract": 1, "run": "R-1", "hook": "deploy-app", "label": "Deploy", "says": "Deploys.\nOn two lines.",
        "agent": "An agent", "reason": "Because.", "folder": abs("p"), "args": {"machine": "box-1", "empty": ""},
        "result": abs("r/result.json"), "exe": abs("runner"), "state": {"n": 1}
    })
}

fn input_agrees(v: &Value, want_valid: bool) {
    let schema = validate(Document::Input, v);
    let crate_ = Input::parse(&v.to_string());
    assert_eq!(schema.is_ok(), want_valid, "schema on {v}: {schema:?}");
    assert_eq!(crate_.is_ok(), want_valid, "crate on {v}: {crate_:?}");
}

#[test]
fn the_schema_and_the_crate_agree_on_inputs() {
    input_agrees(&good_input(), true);
    let mut minimal = good_input();
    for k in ["reason", "folder", "args", "exe", "state"] {
        minimal.as_object_mut().unwrap().remove(k);
    }
    input_agrees(&minimal, true);

    let edits: Vec<(&str, Value)> = vec![
        ("contract", json!(2)),
        ("run", json!("")),
        ("run", json!("a\nb")),
        ("run", json!("x".repeat(65))),
        ("hook", json!("Deploy")),
        ("hook", json!("-x")),
        ("hook", json!("a_b")),
        ("hook", json!("a".repeat(65))),
        ("label", json!(" ")),
        ("label", json!("x".repeat(81))),
        ("says", json!("")),
        ("says", json!("a\u{0}b")),
        ("agent", json!("a\tb")),
        ("agent", json!("a\u{1}b")),
        ("label", json!("\u{1}")),
        ("run", json!("\u{85}")),
        ("says", json!("\u{0}")),
        ("reason", json!("x".repeat(201))),
        ("reason", json!("")),
        ("folder", json!("relative")),
        ("result", json!("result.json")),
        ("exe", json!("")),
        ("args", json!({"Machine": "x"})),
        ("args", json!({"_x": "x"})),
        ("args", json!({"a": 1})),
        ("args", json!({"a": "x\u{0}"})),
        ("state", json!([1])),
        ("surprise", json!(1)),
    ];
    for (field, value) in edits {
        let mut v = good_input();
        v[field] = value;
        input_agrees(&v, false);
    }
    for field in [
        "contract", "run", "hook", "label", "says", "agent", "result",
    ] {
        let mut v = good_input();
        v.as_object_mut().unwrap().remove(field);
        input_agrees(&v, false);
    }
    // An array holding the fields in order: serde's derive alone would read it.
    let fields: Vec<Value> = good_input()
        .as_object()
        .unwrap()
        .values()
        .cloned()
        .collect();
    input_agrees(&json!(fields), false);
}

fn result_agrees(v: &Value, want_valid: bool) {
    let schema = validate(Document::Result, v);
    let crate_ = ResultRead::parse(Some(&v.to_string()));
    let crate_ok = match &crate_ {
        ResultRead::Valid(r) => r.then_asks.as_ref().is_none_or(|q| q.check().is_ok()),
        _ => false,
    };
    assert_eq!(schema.is_ok(), want_valid, "schema on {v}: {schema:?}");
    assert_eq!(crate_ok, want_valid, "crate on {v}: {crate_:?}");
}

fn question() -> Value {
    json!({"title": "Did it work?", "options": [["yes", "Yes"], ["no", "No"]], "recommended": "yes", "notes": false})
}

#[test]
fn the_schema_and_the_crate_agree_on_results() {
    for v in [
        json!({}),
        json!({"text": "t"}),
        json!({"text": null, "data": null, "then_asks": null, "state": null}),
        json!({"data": [1, {"a": null}], "follow_up": []}),
        json!({"text": "t", "data": 5, "follow_up": ["a", ""], "then_asks": question(), "state": {"k": [1]}}),
        json!({"follow_up": (0..20).map(|n| n.to_string()).collect::<Vec<_>>()}),
        json!({"text": "x".repeat(20_000)}),
    ] {
        result_agrees(&v, true);
    }
    let mut q4 = question();
    q4["options"] = json!([["a", "A"], ["b", "B"], ["c", "C"], ["d", "D"]]);
    q4["recommended"] = json!("d");
    result_agrees(&json!({"then_asks": q4}), true);

    for v in [
        json!([]),
        json!("text"),
        json!({"text": 1}),
        json!({"follow_up": "a"}),
        json!({"follow_up": null}),
        json!({"follow_up": [1]}),
        json!({"state": [1]}),
        json!({"state": 1}),
        json!({"colour": "red"}),
        json!({"then_asks": ["Did it work?", [["yes", "Yes"], ["no", "No"]]]}),
        json!({"then_asks": "Did it work?"}),
    ] {
        result_agrees(&v, false);
    }
    let broken: Vec<(&str, Value)> = vec![
        ("title", json!("")),
        ("title", json!("two\nlines")),
        ("title", json!("x".repeat(121))),
        ("options", json!([["a", "A"]])),
        (
            "options",
            json!([["a", "A"], ["b", "B"], ["c", "C"], ["d", "D"], ["e", "E"]]),
        ),
        ("options", json!([["a", "A", "x"], ["b", "B"]])),
        ("options", json!([["a"], ["b", "B"]])),
        ("options", json!([["a", 1], ["b", "B"]])),
        ("options", json!([[" ", "A"], ["b", "B"]])),
        ("options", json!([["a", "x".repeat(121)], ["b", "B"]])),
        ("options", json!([["a", ""], ["b", "B"]])),
        ("notes", json!("no")),
        ("recommended", json!(1)),
        ("extra", json!(1)),
    ];
    for (field, value) in broken {
        let mut q = question();
        q["recommended"] = Value::Null;
        q.as_object_mut().unwrap().remove("recommended");
        q[field] = value;
        result_agrees(&json!({"then_asks": q}), false);
    }
}

#[test]
fn what_the_schema_cannot_say_the_crate_still_refuses() {
    // A value given twice, and a recommendation that isn't a value: the schema
    // takes both, the crate's check refuses both.
    for q in [
        json!({"title": "t", "options": [["a", "A"], ["a", "B"]]}),
        json!({"title": "t", "options": [["a", "A"], ["b", "B"]], "recommended": "c"}),
    ] {
        assert!(validate(Document::ThenAsks, &q).is_ok(), "{q}");
        let parsed: ThenAsks = serde_json::from_value(q.clone()).unwrap();
        assert!(parsed.check().is_err(), "{q}");
    }
}

#[test]
fn the_schema_and_the_crate_agree_on_exit_files() {
    for (v, ok) in [
        (json!({"exit": 0}), true),
        (json!({"exit": -1}), true),
        (json!({"exit": 2_147_483_647}), true),
        (json!({"exit": 2_147_483_648_i64}), false),
        (json!({"exit": "0"}), false),
        (json!({"exit": 1.5}), false),
        (json!({}), false),
        (json!({"exit": 0, "x": 1}), false),
        (json!([0]), false),
    ] {
        assert_eq!(validate(Document::Exit, &v).is_ok(), ok, "schema on {v}");
        assert_eq!(ExitFile::parse(&v.to_string()).is_ok(), ok, "crate on {v}");
    }
}

#[test]
fn the_schema_and_the_crate_agree_on_run_files() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = ignition_hook::RunFolder::new(tmp.path());
    let input = Input::new("R-1", "h", "H", "Does h.", "me");
    folder
        .prepare(&ignition_hook::Plan::new(
            input,
            "hook.ps1",
            ignition_hook::Body::Inline(String::new()),
            ignition_hook::Module::installed(),
        ))
        .unwrap();
    for (v, ok) in [
        (json!({"contract": 1, "script": "hook.ps1"}), true),
        (
            json!({"contract": 1, "script": "Hook.PS1", "host": {"ticket": "t"}}),
            true,
        ),
        (json!({"contract": 1, "script": "../hook.ps1"}), false),
        (json!({"contract": 1, "script": "a\\hook.ps1"}), false),
        (json!({"contract": 1, "script": "C:hook.ps1"}), false),
        (json!({"contract": 1, "script": ".ps1"}), false),
        (json!({"contract": 1, "script": "hook.txt"}), false),
        (json!({"contract": 2, "script": "hook.ps1"}), false),
        (
            json!({"contract": 1, "script": "hook.ps1", "host": []}),
            false,
        ),
        (json!({"contract": 1}), false),
        (json!({"contract": 1, "script": "hook.ps1", "x": 1}), false),
    ] {
        assert_eq!(validate(Document::Run, &v).is_ok(), ok, "schema on {v}");
        std::fs::write(tmp.path().join("run.json"), v.to_string()).unwrap();
        assert_eq!(
            folder.read().is_ok(),
            ok,
            "crate on {v}: {:?}",
            folder.read()
        );
    }
}

#[test]
fn what_the_runner_writes_is_what_the_schema_describes() {
    let tmp = tempfile::tempdir().unwrap();
    let folder = ignition_hook::RunFolder::new(tmp.path().join("run"));
    let mut input = Input::new("R-1", "h", "H", "Does h.", "me");
    input.reason = Some("why".into());
    input.args.insert("a".into(), "b".into());
    let mut plan = ignition_hook::Plan::new(
        input,
        "hook.ps1",
        ignition_hook::Body::Inline(String::new()),
        ignition_hook::Module::installed(),
    );
    plan.host = json!({"k": "v"}).as_object().cloned();
    folder.prepare(&plan).unwrap();
    folder.write_exit(-5).unwrap();
    folder.write_refusal("why").unwrap();
    for (doc, file) in [
        (Document::Input, "input.json"),
        (Document::Run, "run.json"),
        (Document::Exit, "exit.json"),
        (Document::Result, "result.json"),
    ] {
        let v: Value =
            serde_json::from_str(&std::fs::read_to_string(folder.path().join(file)).unwrap())
                .unwrap();
        validate(doc, &v).unwrap_or_else(|e| panic!("{file}: {e:?}"));
    }
}
