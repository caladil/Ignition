//! The arguments document a hook receives (`input.json`), and the
//! compatibility variables a runner may also set: every field checked, every
//! refusal naming its field.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ignition_hook::{CONTRACT, HookError, INPUT_ENV, Input, LegacyEnv};
use serde_json::json;

fn absolute(name: &str) -> String {
    std::env::temp_dir().join(name).display().to_string()
}

fn good() -> Input {
    let mut i = Input::new(
        "R-0042",
        "deploy-app",
        "Deploy the app",
        "Builds and deploys it.",
        "An agent",
    );
    i.result = absolute("run/result.json");
    i
}

fn refused(edit: impl FnOnce(&mut Input), needle: &str) {
    let mut i = good();
    edit(&mut i);
    match i.check() {
        Err(HookError::Invalid(why)) => {
            assert!(why.contains(needle), "{why:?} doesn't name {needle:?}")
        }
        other => panic!("expected a refusal naming {needle:?}, got {other:?}"),
    }
}

#[test]
fn a_new_input_carries_the_contract_and_nothing_optional() {
    let i = Input::new("R-1", "a", "A", "Does a.", "me");
    assert_eq!(i.contract, CONTRACT);
    assert_eq!(CONTRACT, 1);
    assert!(i.reason.is_none() && i.folder.is_none() && i.exe.is_none() && i.state.is_none());
    assert!(i.args.is_empty());
    assert_eq!(i.result, "", "the run folder fills in the result's path");
}

#[test]
fn a_good_input_passes() {
    good().check().unwrap();
    let mut full = good();
    full.reason = Some("one line of why".into());
    full.folder = Some(absolute("project"));
    full.exe = Some(absolute("runner.exe"));
    full.args.insert("machine".into(), "box-1".into());
    full.args
        .insert("deb_file".into(), absolute("a_1.0_all.deb"));
    full.args.insert("flag".into(), String::new());
    full.state = Some(json!({"lit": true}).as_object().unwrap().clone());
    full.check().unwrap();
}

#[test]
fn the_input_variable_is_named() {
    assert_eq!(INPUT_ENV, "IGNITION_HOOK_INPUT");
}

#[test]
fn another_contract_is_refused() {
    refused(|i| i.contract = 2, "contract");
    refused(|i| i.contract = 0, "contract");
}

#[test]
fn the_run_id_is_one_line_of_1_to_64() {
    refused(|i| i.run = String::new(), "`run`");
    refused(|i| i.run = "   ".into(), "`run`");
    refused(|i| i.run = "a\nb".into(), "`run`");
    refused(|i| i.run = "x".repeat(65), "`run`");
    let mut i = good();
    i.run = "x".repeat(64);
    i.check().unwrap();
}

#[test]
fn the_hook_name_is_lowercase_letters_digits_and_hyphens() {
    for bad in [
        "",
        "Deploy",
        "deploy app",
        "-deploy",
        "dé",
        "deploy_app",
        "deploy!",
    ] {
        refused(|i| i.hook = bad.into(), "`hook`");
    }
    refused(|i| i.hook = "a".repeat(65), "`hook`");
    for ok in ["a", "one-off", "x9", "deploy-", &"a".repeat(64)] {
        let mut i = good();
        i.hook = ok.into();
        i.check().unwrap_or_else(|e| panic!("{ok:?}: {e}"));
    }
}

#[test]
fn the_label_is_one_line_of_at_most_80() {
    refused(|i| i.label = String::new(), "`label`");
    refused(|i| i.label = " ".into(), "`label`");
    refused(|i| i.label = "a\tb".into(), "`label`");
    refused(|i| i.label = "x".repeat(81), "`label`");
    let mut i = good();
    i.label = "é".repeat(80);
    i.check().unwrap();
}

#[test]
fn says_is_not_empty_and_may_run_to_lines() {
    refused(|i| i.says = String::new(), "`says`");
    refused(|i| i.says = "\n ".into(), "`says`");
    refused(|i| i.says = "nul\0here".into(), "`says`");
    let mut i = good();
    i.says = "Two sentences.\nOn two lines.".into();
    i.check().unwrap();
}

#[test]
fn the_agent_is_one_line_of_at_most_120() {
    refused(|i| i.agent = String::new(), "`agent`");
    refused(|i| i.agent = "a\rb".into(), "`agent`");
    refused(|i| i.agent = "x".repeat(121), "`agent`");
}

#[test]
fn a_reason_is_one_line_of_at_most_200() {
    refused(|i| i.reason = Some("x".repeat(201)), "`reason`");
    refused(|i| i.reason = Some("a\nb".into()), "`reason`");
    refused(|i| i.reason = Some(String::new()), "`reason`");
    let mut i = good();
    i.reason = Some("x".repeat(200));
    i.check().unwrap();
}

#[test]
fn the_folder_and_exe_are_absolute_when_given() {
    refused(|i| i.folder = Some("relative/dir".into()), "`folder`");
    refused(|i| i.folder = Some(String::new()), "`folder`");
    refused(|i| i.exe = Some("runner".into()), "`exe`");
    refused(
        |i| i.folder = Some(format!("{}\0", absolute("p"))),
        "`folder`",
    );
}

#[test]
fn the_result_is_an_absolute_path() {
    refused(|i| i.result = String::new(), "`result`");
    refused(|i| i.result = "result.json".into(), "`result`");
}

#[test]
fn argument_names_are_lowercase_letters_digits_and_underscores() {
    for bad in ["", "Machine", "deb-file", "1st", "a b", "_x", "é"] {
        refused(
            |i| {
                i.args.insert(bad.into(), "v".into());
            },
            "`args`",
        );
    }
    refused(
        |i| {
            i.args.insert("a".repeat(65), "v".into());
        },
        "`args`",
    );
    for ok in ["a", "deb_file", "x2", "a_"] {
        let mut i = good();
        i.args.insert(ok.into(), "v".into());
        i.check().unwrap_or_else(|e| panic!("{ok:?}: {e}"));
    }
}

#[test]
fn an_argument_value_may_be_anything_but_a_nul() {
    refused(
        |i| {
            i.args.insert("a".into(), "x\0y".into());
        },
        "`args.a`",
    );
    let mut i = good();
    i.args
        .insert("title".into(), "Quotes ' \" and $dollars `n".into());
    i.args.insert("path".into(), "C:\\Program Files\\x".into());
    i.check().unwrap();
}

#[test]
fn parse_reads_a_document_and_checks_it() {
    let doc = good().to_json();
    assert_eq!(Input::parse(&doc).unwrap(), good());
    // A byte-order mark is not part of the document.
    assert_eq!(Input::parse(&format!("\u{feff}{doc}")).unwrap(), good());
}

#[test]
fn parse_refuses_an_unknown_field_a_missing_one_and_a_bad_value() {
    let mut v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    v["surprise"] = json!(1);
    assert!(
        matches!(Input::parse(&v.to_string()), Err(HookError::Invalid(why)) if why.contains("surprise"))
    );

    let mut v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    v.as_object_mut().unwrap().remove("agent");
    assert!(
        matches!(Input::parse(&v.to_string()), Err(HookError::Invalid(why)) if why.contains("agent"))
    );

    let mut v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    v["hook"] = json!("Bad Name");
    assert!(
        matches!(Input::parse(&v.to_string()), Err(HookError::Invalid(why)) if why.contains("`hook`"))
    );

    let mut v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    v["args"] = json!({"n": 1});
    assert!(
        Input::parse(&v.to_string()).is_err(),
        "an argument is a string"
    );

    let mut v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    v["state"] = json!([1, 2]);
    assert!(Input::parse(&v.to_string()).is_err(), "state is an object");

    assert!(Input::parse("not json").is_err());
    assert!(Input::parse("").is_err());

    // serde would read a struct from an array, field by field: refused.
    let fields: Vec<serde_json::Value> = vec![
        json!(1),
        json!("R-1"),
        json!("h"),
        json!("H"),
        json!("Does h."),
        json!("me"),
        json!(null),
        json!(null),
        json!({}),
        json!(std::env::temp_dir().join("r.json").display().to_string()),
    ];
    assert!(
        matches!(Input::parse(&json!(fields).to_string()), Err(HookError::Invalid(why)) if why.contains("as an object"))
    );
}

#[test]
fn the_document_leaves_out_what_is_not_given() {
    let v: serde_json::Value = serde_json::from_str(&good().to_json()).unwrap();
    let keys: Vec<&str> = v.as_object().unwrap().keys().map(String::as_str).collect();
    assert_eq!(
        keys,
        [
            "agent", "args", "contract", "hook", "label", "result", "run", "says"
        ]
    );
}

// ── The compatibility variables ─────────────────────────────────────────────

#[test]
fn a_legacy_prefix_is_uppercase_letters_digits_and_underscores() {
    for bad in ["", "lower", "A-B", "1AB", "A B", "_A", "IGNITION_HOOK"] {
        assert!(LegacyEnv::new(bad).is_err(), "{bad:?}");
    }
    for ok in ["DOCKET", "RUNNER", "X", "A_B2"] {
        LegacyEnv::new(ok).unwrap_or_else(|e| panic!("{ok:?}: {e}"));
    }
}

#[test]
fn the_legacy_variables_mirror_the_document() {
    let mut i = good();
    i.reason = Some("why".into());
    i.folder = Some(absolute("project"));
    i.exe = Some(absolute("runner.exe"));
    i.args.insert("machine".into(), "box-1".into());
    i.args.insert("deb_file".into(), "a.deb".into());
    let env = LegacyEnv::new("HOST").unwrap();
    let set = env.vars(&i);
    let want = vec![
        ("HOST_RESULT".to_string(), i.result.clone()),
        ("HOST_ITEM".to_string(), "R-0042".to_string()),
        ("HOST_AGENT".to_string(), "An agent".to_string()),
        ("HOST_PROJECT".to_string(), absolute("project")),
        ("HOST_EXE".to_string(), absolute("runner.exe")),
        ("HOST_REASON".to_string(), "why".to_string()),
        ("HOST_ARG_DEB_FILE".to_string(), "a.deb".to_string()),
        ("HOST_ARG_MACHINE".to_string(), "box-1".to_string()),
    ];
    assert_eq!(set, want);
    assert!(env.unset(&i).is_empty());
}

#[test]
fn a_legacy_variable_with_no_value_is_unset_not_inherited() {
    let i = good();
    let env = LegacyEnv::new("HOST").unwrap();
    let names: Vec<String> = env.vars(&i).into_iter().map(|(k, _)| k).collect();
    assert_eq!(names, ["HOST_RESULT", "HOST_ITEM", "HOST_AGENT"]);
    assert_eq!(env.unset(&i), ["HOST_PROJECT", "HOST_EXE", "HOST_REASON"]);
    assert_eq!(env.prefix(), "HOST");
    assert_eq!(env.arg_prefix(), "HOST_ARG_");
}
