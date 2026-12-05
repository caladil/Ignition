//! The AXI conformance suite (ADR-005 §5, SPEC-03).
//!
//! Lifted from MyBooks' `crates/mybooks-axi/tests/conformance.rs`, where each
//! case was a behaviour Sudoku or Trends already tested, restated against the
//! module so that porting those tools is a matter of running a suite that
//! already describes them. Every lifted test keeps the name of the sibling test
//! it came from, and every lifted assertion is byte-identical to MyBooks'.
//!
//! The cases added in the lift are marked "Added in the lift", each with the
//! dialect it serves.
//!
//! The places the siblings disagree are recorded as explicit expectations
//! under "Divergences", so a migration changes them deliberately.
//!
//! Cases that need a real binary (the bare command shows content, not help;
//! `--format json` on a real command; the process's exit status) belong to
//! each consumer's own CLI tests, as they do in MyBooks' `cmd/mybooks/tests`.
//!
//! The module is behind the `axi` feature, which Ignition's own dev-dependency
//! on itself turns on for every test build. There is deliberately no
//! `#![cfg(feature = "axi")]` here: if the feature were ever off, this file
//! must fail to compile rather than pass by testing nothing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::collections::BTreeMap;
use std::process::ExitCode;

use clap::{Arg, Command};
use ignition::axi::listing::{aligned, count, headline, limit, range, truncation, truncation_open};
use ignition::axi::{
    ClapOutcome, Exit, Failure, Format, Hints, from_clap, is_kind, json_document, kind_from,
};

/// A small command shaped like the family's: verbs, a required subcommand
/// group, a global `--format`, and a numeric flag.
fn command() -> Command {
    Command::new("tool")
        .version("1.2.3")
        .arg(
            Arg::new("format")
                .long("format")
                .global(true)
                .value_parser(Format::NAMES),
        )
        .subcommand(
            Command::new("list").arg(
                Arg::new("limit")
                    .long("limit")
                    .value_parser(clap::value_parser!(u32)),
            ),
        )
        .subcommand(
            Command::new("group")
                .subcommand_required(true)
                .arg_required_else_help(true)
                .subcommand(Command::new("inner")),
        )
        .subcommand(Command::new("need").arg(Arg::new("name").required(true).value_name("NAME")))
}

fn parse(args: &[&str]) -> ClapOutcome {
    match command().try_get_matches_from(args) {
        Ok(_) => panic!("{args:?} parsed, but should not have"),
        Err(error) => from_clap(&error, "tool"),
    }
}

fn refusal(args: &[&str]) -> Failure {
    match parse(args) {
        ClapOutcome::Refuse(failure) => failure,
        ClapOutcome::Print(text) => panic!("{args:?} printed instead of refusing:\n{text}"),
    }
}

// ── Failures ────────────────────────────────────────────────────────────────

/// From Trends `failure.rs` `a_failure_renders_its_kind_and_numbered_help`.
#[test]
fn a_failure_renders_its_kind_and_numbered_help() {
    let text = Failure::new(
        "no-match",
        "no book called \"Wuthering Hieghts\"",
        Exit::NotFound,
    )
    .help("mybooks book \"wuthering\"")
    .help("mybooks --help")
    .render();
    assert_eq!(
        text,
        "error[no-match]: no book called \"Wuthering Hieghts\"\n\
         help[1]: mybooks book \"wuthering\"\n\
         help[2]: mybooks --help\n"
    );
}

/// From Sudoku `a_refused_line_reports_its_kind_on_stderr_and_exits_2`: a
/// refusal is one `error[<kind>]` line (plus hints) and nothing else.
#[test]
fn a_refusal_is_its_kind_and_message_on_one_line() {
    let failure = Failure::usage("the export has no Title column");
    assert_eq!(
        failure.render(),
        "error[usage]: the export has no Title column\n"
    );
    assert_eq!(failure.exit.code(), 2);
}

/// From Trends `an_unknown_field_is_a_usage_error_that_names_the_known_ones`.
#[test]
fn an_unknown_field_is_a_usage_error_that_names_the_known_ones() {
    let failure = Failure::unknown_field("colour", &["title", "author", "rating"]);
    assert_eq!(failure.kind, "unknown-field");
    assert_eq!(failure.exit, Exit::Usage);
    assert!(
        failure
            .message
            .contains("known fields: title, author, rating"),
        "{}",
        failure.message
    );
}

/// Added in the lift, for Sudoku and Trends: both carry an upstream code as
/// the kind where one exists (Sudoku SPEC-05 §2, Trends ADR-013 §4.1). An
/// upstream code in another casing becomes kebab-case rather than crashing a
/// debug build, as MyBooks' `debug_assert!` would have (ADR-005 §4.1).
#[test]
fn an_upstream_code_becomes_a_kebab_case_kind() {
    for (code, kind) in [
        ("not_found", "not-found"),
        ("not_permitted", "not-permitted"),
        ("NotFound", "not-found"),
        ("BadUrl", "bad-url"),
        ("TLS failure", "tls-failure"),
        ("HTTPError", "httperror"),
        ("  --no--match--  ", "no-match"),
        ("api.v2.timeout", "api-v2-timeout"),
        ("usage", "usage"),
        ("bad-export2", "bad-export2"),
        ("", "unspecified"),
        ("—", "unspecified"),
    ] {
        assert_eq!(kind_from(code), kind, "{code:?}");
        assert!(is_kind(&kind_from(code)), "{code:?}");
    }
    let failure = Failure::new("not_found", "no stream called \"wieght\"", Exit::NotFound);
    assert_eq!(failure.kind, "not-found");
    assert_eq!(
        failure.render(),
        "error[not-found]: no stream called \"wieght\"\n"
    );
}

/// Added in the lift: the fields are public, so a kind can be written
/// directly; it is still normalized on its way to stderr.
#[test]
fn a_kind_written_directly_is_normalized_when_rendered() {
    let failure = Failure {
        kind: "not_found".to_owned(),
        message: "gone".to_owned(),
        help: vec![],
        exit: Exit::NotFound,
    };
    assert_eq!(failure.render(), "error[not-found]: gone\n");
}

/// Added in the lift, for all three tools' `fn main() -> ExitCode`.
#[test]
fn an_exit_becomes_the_process_exit_code() {
    for exit in [
        Exit::Ok,
        Exit::Runtime,
        Exit::Usage,
        Exit::NotFound,
        Exit::Auth,
        Exit::Unreachable,
    ] {
        assert_eq!(
            format!("{:?}", ExitCode::from(exit)),
            format!("{:?}", ExitCode::from(exit.code())),
            "{exit:?}"
        );
    }
}

// ── Usage errors from the command line ──────────────────────────────────────

/// From Sudoku `an_unknown_verb_is_a_usage_error`.
#[test]
fn an_unknown_verb_is_a_usage_error() {
    let failure = refusal(&["tool", "frobnicate"]);
    assert_eq!(failure.kind, "usage");
    assert_eq!(failure.exit.code(), 2);
    assert_eq!(failure.help, vec!["tool --help".to_owned()]);
}

/// From Trends `an_unknown_flag_is_a_usage_error_with_exit_status_2`.
#[test]
fn an_unknown_flag_is_a_usage_error_with_exit_status_2() {
    let failure = refusal(&["tool", "list", "--limt", "3"]);
    assert_eq!(failure.kind, "usage");
    assert_eq!(failure.exit.code(), 2);
    assert!(failure.message.contains("--limt"), "{}", failure.message);
}

/// From Trends `a_malformed_value_is_a_usage_error_too`.
#[test]
fn a_malformed_value_is_a_usage_error_too() {
    for args in [
        vec!["tool", "list", "--limit", "twelve"],
        vec!["tool", "list", "--format", "xml"],
    ] {
        let failure = refusal(&args);
        assert_eq!(failure.exit.code(), 2, "{args:?}");
        assert_eq!(failure.kind, "usage", "{args:?}");
    }
}

/// From Sudoku `puzzle_without_a_verb_is_a_usage_error`: clap shows help when
/// a required verb is missing, but that is still a refusal, not a result.
#[test]
fn a_group_without_its_verb_is_a_usage_error() {
    let failure = refusal(&["tool", "group"]);
    assert_eq!(failure.exit.code(), 2);
}

/// Added in the lift, from MyBooks `79095db` ("usage errors name the missing
/// argument"), which changed `clap_errors.rs` without a conformance case:
/// clap names a missing argument on the line after its first, and the
/// refusal carries it.
#[test]
fn a_missing_argument_is_a_usage_error_that_names_it() {
    let failure = refusal(&["tool", "need"]);
    assert_eq!(failure.exit, Exit::Usage);
    assert_eq!(
        failure.message,
        "the following required arguments were not provided: <NAME>"
    );
    assert_eq!(failure.help, vec!["tool --help".to_owned()]);
}

/// From Sudoku `help_and_version_succeed_on_stdout`.
#[test]
fn help_and_version_are_results_not_errors() {
    match parse(&["tool", "--help"]) {
        ClapOutcome::Print(text) => assert!(text.contains("list"), "{text}"),
        ClapOutcome::Refuse(failure) => panic!("--help refused: {failure:?}"),
    }
    match parse(&["tool", "--version"]) {
        ClapOutcome::Print(text) => assert!(text.starts_with("tool 1.2.3"), "{text}"),
        ClapOutcome::Refuse(failure) => panic!("--version refused: {failure:?}"),
    }
}

/// Added in the lift, for AXI principle 10 ("`--help` on every verb, through
/// Ignition's CLI surface", Sudoku ADR-007 §2, Trends ADR-013 §4.1): the
/// module composes with `ignition::cli::Cli`, help verb included.
#[test]
fn the_ignition_cli_surface_speaks_axi() {
    let cli = ignition::cli::Cli::new("tool").version("1.2.3");
    let command = || {
        cli.command().subcommand(Command::new("list")).arg(
            Arg::new("format")
                .long("format")
                .value_parser(Format::NAMES),
        )
    };
    let outcome = |args: &[&str]| match command().try_get_matches_from(args) {
        Ok(_) => panic!("{args:?} parsed, but should not have"),
        Err(error) => from_clap(&error, "tool"),
    };
    for args in [
        &["tool", "--help"][..],
        &["tool", "help"][..],
        &["tool", "help", "list"][..],
    ] {
        match outcome(args) {
            ClapOutcome::Print(text) => assert!(text.contains("list"), "{args:?}: {text}"),
            ClapOutcome::Refuse(failure) => panic!("{args:?} refused: {failure:?}"),
        }
    }
    match outcome(&["tool", "--version"]) {
        ClapOutcome::Print(text) => assert!(text.starts_with("tool 1.2.3"), "{text}"),
        ClapOutcome::Refuse(failure) => panic!("--version refused: {failure:?}"),
    }
    match outcome(&["tool", "--format", "yaml"]) {
        ClapOutcome::Refuse(failure) => {
            assert_eq!(failure.exit, Exit::Usage);
            assert!(failure.render().starts_with("error[usage]: "));
        }
        ClapOutcome::Print(text) => panic!("a bad --format printed:\n{text}"),
    }
}

// ── Formats ─────────────────────────────────────────────────────────────────

/// From Sudoku `bare_sudoku_as_json_is_one_document` and
/// `check_as_json_is_one_document`: one document, one line, then a newline.
#[test]
fn json_is_exactly_one_document() {
    let text = json_document(&serde_json::json!({"books": 0, "snapshot": null})).unwrap();
    assert!(text.ends_with('\n'));
    assert_eq!(text.lines().count(), 1);
    let value: serde_json::Value = serde_json::from_str(text.trim()).unwrap();
    assert_eq!(value["books"], 0);
}

#[test]
fn an_unknown_format_is_a_usage_error_naming_the_known_ones() {
    let failure = Format::parse("xml").unwrap_err();
    assert_eq!(failure.exit, Exit::Usage);
    assert!(
        failure.message.contains("known formats: text, json"),
        "{}",
        failure.message
    );
    assert_eq!(Format::parse("json").unwrap(), Format::Json);
}

/// Added in the lift: a value JSON cannot hold is a runtime failure of kind
/// `internal`, never a panic and never half a document on stdout.
#[test]
fn a_value_json_cannot_hold_is_an_internal_failure() {
    let mut map = BTreeMap::new();
    map.insert((1_u8, 2_u8), "a tuple key");
    let failure = json_document(&map).unwrap_err();
    assert_eq!(failure.kind, "internal");
    assert_eq!(failure.exit, Exit::Runtime);
}

// ── Listings ────────────────────────────────────────────────────────────────

/// From Sudoku `steps_lists_the_path_truncated_with_a_size_hint_or_whole_with_all`.
#[test]
fn a_listing_truncates_with_a_size_hint_or_shows_everything_with_all() {
    let rows: Vec<u32> = (1..=51).collect();
    let (shown, line) = limit(&rows, 30, false);
    assert_eq!(shown.len(), 30);
    assert_eq!(line.as_deref(), Some("(showing 30 of 51 — use --all)"));

    let (shown, line) = limit(&rows, 30, true);
    assert_eq!(shown.len(), 51);
    assert!(line.is_none());

    let (shown, line) = limit(&rows[..12], 30, false);
    assert_eq!(shown.len(), 12);
    assert!(line.is_none(), "a short listing is never marked truncated");
    assert_eq!(truncation(15, 214), "(showing 15 of 214 — use --all)");
}

/// Added in the lift, for Trends: a paged read that stops one row past its
/// limit knows only that more exist, and says so in the same shape.
#[test]
fn a_listing_whose_total_is_unknown_says_at_least_how_many() {
    assert_eq!(truncation_open(200), "(showing 200 of 201+ — use --all)");
    assert_eq!(truncation_open(0), "(showing 0 of 1+ — use --all)");
}

/// AXI principle 5, as Sudoku SPEC-05 states it ("0 games in window"): an
/// empty result is a sentence, never a blank stdout.
#[test]
fn an_empty_result_is_stated() {
    assert_eq!(count(0, "dnf book", "dnf books"), "0 dnf books");
    assert_eq!(count(1, "book", "books"), "1 book");
    assert_eq!(count(12, "book", "books"), "12 books");
}

/// Added in the lift, from Sudoku SPEC-05 §1 (`12 games · 2026-09-01..2026-10-11`,
/// `<n> knobs · <m> overridden`) and MyBooks' headlines: a count first, then
/// the range or other aggregates, joined by ` · `.
#[test]
fn a_headline_is_its_count_then_its_aggregates() {
    assert_eq!(
        headline(&[
            count(12, "game", "games"),
            range("2026-09-01", "2026-10-11")
        ]),
        "12 games · 2026-09-01..2026-10-11"
    );
    assert_eq!(
        headline(&["40 knobs", "", "3 overridden"]),
        "40 knobs · 3 overridden"
    );
    assert_eq!(headline(&[count(0, "game", "games")]), "0 games");
    assert_eq!(range(1, 51), "1..51");
}

/// From Trends `reads.rs` `columns_line_up_and_the_last_is_not_padded`.
#[test]
fn columns_line_up_and_the_last_is_not_padded() {
    let text = aligned(&[
        vec!["Ann Example".into(), "12".into(), "5.0".into()],
        vec!["T. Example".into(), "3".into(), "4.33".into()],
        vec![
            "An Author With A Long Name".into(),
            "104".into(),
            "3.9".into(),
        ],
    ]);
    assert_eq!(
        text,
        "Ann Example                 12   5.0\n\
         T. Example                  3    4.33\n\
         An Author With A Long Name  104  3.9\n"
    );
    assert!(text.lines().all(|line| !line.ends_with(' ')));
}

/// Widths count characters, so `…` and `★` line up like ASCII.
#[test]
fn columns_and_hints_count_characters_not_bytes() {
    let text = aligned(&[vec!["5★".into(), "x".into()], vec!["ab".into(), "y".into()]]);
    assert_eq!(text, "5★  x\nab  y\n");
}

/// Added in the lift: rows of uneven length still line up, and an empty
/// listing renders as nothing (its headline is what states it).
#[test]
fn uneven_rows_line_up_and_no_rows_render_nothing() {
    let text = aligned(&[
        vec!["a".into(), "bb".into(), "c".into()],
        vec!["dddd".into()],
        vec!["e".into(), "f".into()],
    ]);
    assert_eq!(text, "a     bb  c\ndddd\ne     f\n");
    assert_eq!(aligned(&[]), "");
}

// ── Hints ───────────────────────────────────────────────────────────────────

/// Sudoku and Trends both print `help[n]:` after a result; Trends aligns the
/// descriptions (`main.rs` overview). MyBooks does as Trends does.
#[test]
fn hints_are_numbered_and_their_descriptions_line_up() {
    let text = Hints::new()
        .hint("mybooks profile", "taste, pre-computed")
        .hint(
            "mybooks authors <names…>",
            "check a list against the library",
        )
        .hint("mybooks --help", "")
        .render();
    assert_eq!(
        text,
        "help[1]: mybooks profile            taste, pre-computed\n\
         help[2]: mybooks authors <names…>   check a list against the library\n\
         help[3]: mybooks --help\n"
    );
    assert_eq!(Hints::new().render(), "");
}

// ── Divergences between the siblings (MyBooks ADR-003 §1, ADR-005 §4) ───────
//
// These pin the choice the module made where Sudoku and Trends disagree. When
// a sibling migrates to `ignition::axi`, it is these expectations it adopts.
// Two more divergences are not testable here because they live in the
// siblings' own binaries, and are recorded in SPEC-03 §8: Trends parses with
// clap's `get_matches()`, so its usage errors are clap's own text rather than
// `error[usage]`; and Trends offers a third format, `csv`, which stays its own.

/// Sudoku writes kinds in kebab-case (`no-data-dir`); Trends in snake_case
/// (`not_found`). The module follows Sudoku.
#[test]
fn divergence_error_kinds_are_kebab_case_as_in_sudoku_not_snake_case_as_in_trends() {
    for kind in [
        "usage",
        "no-match",
        "unknown-field",
        "hardcover-unreachable",
        "bad-export2",
    ] {
        assert!(is_kind(kind), "{kind}");
    }
    for kind in [
        "not_found",
        "Usage",
        "",
        "-usage",
        "usage-",
        "no--match",
        "no match",
    ] {
        assert!(!is_kind(kind), "{kind:?}");
    }
}

/// Sudoku exits 0 ok, 1 runtime, 2 usage, 3 not found, 4 auth, 5 unreachable;
/// Trends exits 1 for every failure and 2 for usage. The module follows Sudoku.
#[test]
fn divergence_exit_codes_are_sudokus_table_not_trends_one_for_everything() {
    let table = [
        (Exit::Ok, 0),
        (Exit::Runtime, 1),
        (Exit::Usage, 2),
        (Exit::NotFound, 3),
        (Exit::Auth, 4),
        (Exit::Unreachable, 5),
    ];
    for (exit, code) in table {
        assert_eq!(exit.code(), code, "{exit:?}");
    }
}
