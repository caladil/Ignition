//! What a hook hands back: `result.json` (text, data, follow-up steps, a
//! closing question, state) and `exit.json`. A file that is not valid is
//! reported, never guessed at.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ignition_hook::{
    ExitFile, FOLLOW_UP_MAX, HookResult, ResultRead, TEXT_MAX, THEN_ASKS_OPTIONS_MAX, TITLE_MAX,
    ThenAsks, ThenAsksError, cut_text,
};
use serde_json::json;

fn question() -> ThenAsks {
    ThenAsks {
        title: "Did the lights go off?".into(),
        options: vec![
            ("yes".into(), "Yes".into()),
            ("no".into(), "No, see my note".into()),
        ],
        recommended: Some("yes".into()),
        notes: true,
    }
}

#[test]
fn no_file_or_a_blank_one_is_no_result() {
    assert_eq!(ResultRead::parse(None), ResultRead::Missing);
    assert_eq!(ResultRead::parse(Some("")), ResultRead::Missing);
    assert_eq!(ResultRead::parse(Some("  \n")), ResultRead::Missing);
    assert_eq!(ResultRead::parse(Some("\u{feff}")), ResultRead::Missing);
}

#[test]
fn a_text_result_is_read() {
    let r = ResultRead::parse(Some(r#"{"text":"done"}"#));
    assert_eq!(
        r,
        ResultRead::Valid(HookResult {
            text: Some("done".into()),
            ..HookResult::default()
        })
    );
}

#[test]
fn a_byte_order_mark_is_skipped() {
    let r = ResultRead::parse(Some("\u{feff}{\"text\":\"done\"}"));
    assert!(matches!(r, ResultRead::Valid(HookResult { text: Some(t), .. }) if t == "done"));
}

#[test]
fn every_field_is_read() {
    let raw = json!({
        "text": "t",
        "data": {"n": 1, "list": [1, 2]},
        "follow_up": ["Pair it again", "Check the screen"],
        "then_asks": {"title": "Did the lights go off?", "options": [["yes", "Yes"], ["no", "No, see my note"]], "recommended": "yes"},
        "state": {"lit": true, "count": 3}
    })
    .to_string();
    let ResultRead::Valid(r) = ResultRead::parse(Some(&raw)) else {
        panic!("valid")
    };
    assert_eq!(r.text.as_deref(), Some("t"));
    assert_eq!(r.data, Some(json!({"n": 1, "list": [1, 2]})));
    assert_eq!(r.follow_up, ["Pair it again", "Check the screen"]);
    assert_eq!(r.then_asks, Some(question()));
    assert_eq!(
        r.state,
        Some(
            json!({"lit": true, "count": 3})
                .as_object()
                .unwrap()
                .clone()
        )
    );
}

#[test]
fn a_null_is_the_same_as_leaving_a_field_out() {
    let ResultRead::Valid(r) = ResultRead::parse(Some(
        r#"{"text":null,"data":null,"then_asks":null,"state":null}"#,
    )) else {
        panic!("valid")
    };
    assert_eq!(r, HookResult::default());
}

#[test]
fn an_empty_object_is_a_valid_empty_result() {
    assert_eq!(
        ResultRead::parse(Some("{}")),
        ResultRead::Valid(HookResult::default())
    );
}

#[test]
fn what_is_not_valid_is_reported_with_why() {
    for (raw, needle) in [
        ("not json", "expected"),
        (r#"{"text":"t","surprise":1}"#, "surprise"),
        (r#"{"text":5}"#, "invalid type"),
        (r#"{"follow_up":"one"}"#, "invalid type"),
        (r#"{"follow_up":null}"#, "invalid type"),
        (r#"{"state":[1]}"#, "invalid type"),
        (r#"{"state":"lit"}"#, "invalid type"),
        (
            r#"{"then_asks":{"title":"t","options":[["a","A","extra"],["b","B"]]}}"#,
            "3 parts",
        ),
        (
            r#"{"then_asks":{"title":"t","options":[["a"],["b","B"]]}}"#,
            "1 parts",
        ),
        (
            r#"{"then_asks":{"title":"t","options":[["a","A"],["b","B"]],"colour":"red"}}"#,
            "colour",
        ),
        ("[1,2]", "invalid type"),
        // serde would read a struct from an array, field by field: refused.
        ("[]", "a result, as an object"),
        (r#"["text"]"#, "a result, as an object"),
        (
            r#"{"then_asks":["Did it?",[["a","A"],["b","B"]]]}"#,
            "a closing question, as an object",
        ),
    ] {
        match ResultRead::parse(Some(raw)) {
            ResultRead::Invalid(why) => assert!(
                why.contains(needle),
                "{raw}: {why:?} doesn't say {needle:?}"
            ),
            other => panic!("{raw}: expected Invalid, got {other:?}"),
        }
    }
}

#[test]
fn notes_are_on_unless_written_off() {
    let q: ThenAsks =
        serde_json::from_str(r#"{"title":"t","options":[["a","A"],["b","B"]]}"#).unwrap();
    assert!(q.notes);
    assert!(q.recommended.is_none());
    let q: ThenAsks =
        serde_json::from_str(r#"{"title":"t","options":[["a","A"],["b","B"]],"notes":false}"#)
            .unwrap();
    assert!(!q.notes);
}

#[test]
fn a_question_is_written_back_as_it_was_read() {
    let q = question();
    let text = serde_json::to_string(&q).unwrap();
    assert_eq!(serde_json::from_str::<ThenAsks>(&text).unwrap(), q);
    let v: serde_json::Value = serde_json::from_str(&text).unwrap();
    assert_eq!(
        v["options"],
        json!([["yes", "Yes"], ["no", "No, see my note"]])
    );
    let bare = ThenAsks {
        recommended: None,
        ..question()
    };
    let v = serde_json::to_value(&bare).unwrap();
    assert!(
        v.get("recommended").is_none(),
        "an absent recommendation is left out"
    );
}

#[test]
fn a_good_question_passes_its_check() {
    question().check().unwrap();
    let four = ThenAsks {
        options: (0..THEN_ASKS_OPTIONS_MAX)
            .map(|n| (format!("v{n}"), format!("Label {n}")))
            .collect(),
        recommended: None,
        ..question()
    };
    four.check().unwrap();
    assert_eq!(THEN_ASKS_OPTIONS_MAX, 4);
    assert_eq!(TITLE_MAX, 120);
}

#[test]
fn a_question_is_checked_field_by_field() {
    let refused = |edit: &dyn Fn(&mut ThenAsks), want: ThenAsksError| {
        let mut q = question();
        edit(&mut q);
        assert_eq!(q.check(), Err(want.clone()), "{q:?}");
        assert!(!want.to_string().is_empty());
    };
    refused(&|q| q.title = String::new(), ThenAsksError::Title);
    refused(&|q| q.title = "two\nlines".into(), ThenAsksError::Title);
    refused(
        &|q| q.title = "x".repeat(TITLE_MAX + 1),
        ThenAsksError::Title,
    );
    refused(&|q| q.options.truncate(1), ThenAsksError::OptionCount(1));
    refused(
        &|q| q.options = (0..5).map(|n| (format!("v{n}"), "L".into())).collect(),
        ThenAsksError::OptionCount(5),
    );
    refused(
        &|q| q.options[1].0 = " ".into(),
        ThenAsksError::Value(" ".into()),
    );
    refused(
        &|q| q.options[1].0 = "a\nb".into(),
        ThenAsksError::Value("a\nb".into()),
    );
    refused(
        &|q| q.options[1].0 = "yes".into(),
        ThenAsksError::Twice("yes".into()),
    );
    refused(
        &|q| q.options[1].1 = String::new(),
        ThenAsksError::Label("no".into()),
    );
    refused(
        &|q| q.options[1].1 = "x".repeat(TITLE_MAX + 1),
        ThenAsksError::Label("no".into()),
    );
    refused(
        &|q| q.recommended = Some("perhaps".into()),
        ThenAsksError::Recommended("perhaps".into()),
    );
}

#[test]
fn a_label_is_looked_up_by_value() {
    let q = question();
    assert_eq!(q.label("no"), "No, see my note");
    assert_eq!(q.label("other"), "other");
}

#[test]
fn follow_up_steps_are_trimmed_emptied_and_capped() {
    let r = HookResult {
        follow_up: vec!["  one ".into(), String::new(), "   ".into(), "two".into()],
        ..HookResult::default()
    };
    assert_eq!(r.follow_up_steps(), ["one", "two"]);
    let many = HookResult {
        follow_up: (0..20).map(|n| format!("step {n}")).collect(),
        ..HookResult::default()
    };
    assert_eq!(many.follow_up_steps().len(), FOLLOW_UP_MAX);
    assert_eq!(FOLLOW_UP_MAX, 9);
    assert_eq!(many.follow_up_steps()[8], "step 8");
}

#[test]
fn text_is_cut_at_the_limit_by_characters_not_bytes() {
    assert_eq!(TEXT_MAX, 16_000);
    assert_eq!(cut_text("short"), "short");
    let exactly = "é".repeat(TEXT_MAX);
    assert_eq!(cut_text(&exactly), exactly);
    let over = "é".repeat(TEXT_MAX + 5);
    let cut = cut_text(&over);
    assert!(cut.ends_with("\n[cut short]"));
    assert_eq!(
        cut.chars().count(),
        TEXT_MAX + "\n[cut short]".chars().count()
    );
}

// ── exit.json ──────────────────────────────────────────────────────────────

#[test]
fn an_exit_file_is_one_exit_code() {
    assert_eq!(
        ExitFile::parse(r#"{"exit":0}"#).unwrap(),
        ExitFile { exit: 0 }
    );
    assert_eq!(
        ExitFile::parse(r#"{"exit":-1}"#).unwrap(),
        ExitFile { exit: -1 }
    );
    assert_eq!(
        ExitFile::parse("\u{feff}{\"exit\":3}").unwrap(),
        ExitFile { exit: 3 }
    );
    assert_eq!(
        serde_json::to_string(&ExitFile { exit: 7 }).unwrap(),
        r#"{"exit":7}"#
    );
}

#[test]
fn an_exit_file_that_is_not_one_exit_code_is_refused() {
    for raw in [
        "",
        "{}",
        r#"{"exit":"0"}"#,
        r#"{"exit":1.5}"#,
        r#"{"exit":0,"x":1}"#,
        r#"{"exit":99999999999}"#,
        "0",
        "[0]",
    ] {
        assert!(ExitFile::parse(raw).is_err(), "{raw:?}");
    }
}
