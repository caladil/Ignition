//! The build rule (ADR-004): `ignition-tls` is the only place in a workspace
//! that makes a TLS config, names a rustls provider or builds an HTTP agent.
//! Anywhere else, ureq's own default would quietly pick `ring` and a
//! classical key exchange, and rustls's `builder()` would panic with two
//! providers compiled in. A consuming workspace calls
//! `ignition_tls::forbidden_uses` from a test of its own; this file proves the
//! function on temporary trees, and holds Ignition's own workspace to it.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::Path;

use ignition_tls::forbidden_uses;

fn tree(files: &[(&str, &str)]) -> tempfile::TempDir {
    let dir = tempfile::tempdir().unwrap();
    for (name, text) in files {
        let path = dir.path().join(name);
        std::fs::create_dir_all(path.parent().unwrap()).unwrap();
        std::fs::write(path, text).unwrap();
    }
    dir
}

#[test]
fn only_ignition_tls_makes_a_tls_config_or_an_http_agent_in_ignition() {
    let workspace = Path::new(env!("CARGO_MANIFEST_DIR")).join("..").join("..");
    let ours = Path::new(env!("CARGO_MANIFEST_DIR"));
    let found = forbidden_uses(&workspace, &[ours]);
    assert!(
        found.is_empty(),
        "outside ignition-tls:\n{}",
        found.join("\n")
    );
}

#[test]
fn the_rule_finds_what_it_forbids() {
    let dir = tree(&[(
        "cmd/x/src/main.rs",
        "fn a() { let _ = ureq::AgentBuilder::new().build(); }\n\
         // ureq::get( in a comment is fine\n\
         fn b() { let p = rustls::crypto::ring::default_provider(); }\n",
    )]);
    let found = forbidden_uses(dir.path(), &[]);
    assert_eq!(found.len(), 2, "{found:#?}");
    assert!(found[0].contains("main.rs:1"), "{found:#?}");
    assert!(found[1].contains("main.rs:3"), "{found:#?}");
}

#[test]
fn each_finding_names_the_pattern_and_why() {
    let dir = tree(&[(
        "src/lib.rs",
        "fn a() { ureq::get(\"https://example.test\"); }\n",
    )]);
    let found = forbidden_uses(dir.path(), &[]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].contains("`ureq::get(`"), "{found:#?}");
    assert!(
        found[0].contains("ignition_tls::agent"),
        "the reason names the way in: {found:#?}"
    );
}

#[test]
fn every_forbidden_pattern_is_found() {
    let uses = [
        "rustls::crypto::ring::default_provider()",
        "rustls::crypto::aws_lc_rs::default_provider()",
        "rustls::ClientConfig::builder()",
        "rustls::ServerConfig::builder()",
        "rustls::ClientConfig::builder_with_provider(p)",
        "rustls::ServerConfig::builder_with_provider(p)",
        "ureq::AgentBuilder::new()",
        "ureq::agent()",
        "ureq::get(u)",
        "ureq::post(u)",
        "ureq::put(u)",
        "ureq::delete(u)",
        "ureq::request(m, u)",
        "reqwest::Client::new()",
        "reqwest::blocking::Client::new()",
    ];
    for one in uses {
        let dir = tree(&[("src/lib.rs", &format!("fn f() {{ let _ = {one}; }}\n"))]);
        let found = forbidden_uses(dir.path(), &[]);
        assert!(!found.is_empty(), "{one} was not found");
    }
}

#[test]
fn a_clean_workspace_has_no_findings() {
    let dir = tree(&[("crates/a/src/lib.rs", "pub fn f() -> u8 { 1 }\n")]);
    assert!(forbidden_uses(dir.path(), &[]).is_empty());
}

#[test]
fn an_allowed_folder_is_skipped_and_only_it() {
    let dir = tree(&[
        (
            "crates/adapter/src/lib.rs",
            "fn a() { let _ = ureq::AgentBuilder::new(); }\n",
        ),
        (
            "crates/app/src/lib.rs",
            "fn a() { let _ = ureq::AgentBuilder::new(); }\n",
        ),
    ]);
    let adapter = dir.path().join("crates").join("adapter");
    let found = forbidden_uses(dir.path(), &[&adapter]);
    assert_eq!(found.len(), 1, "{found:#?}");
    assert!(found[0].contains("app"), "{found:#?}");
}

#[test]
fn several_folders_can_be_allowed() {
    let dir = tree(&[
        ("a/src/lib.rs", "fn a() { let _ = ureq::agent(); }\n"),
        ("b/src/lib.rs", "fn a() { let _ = ureq::agent(); }\n"),
    ]);
    let (a, b) = (dir.path().join("a"), dir.path().join("b"));
    assert!(forbidden_uses(dir.path(), &[&a, &b]).is_empty());
}

#[test]
fn build_output_and_vendored_folders_are_skipped() {
    let dir = tree(&[
        (
            "target/debug/build/x/out/gen.rs",
            "fn a() { let _ = ureq::agent(); }\n",
        ),
        (".git/hooks/x.rs", "fn a() { let _ = ureq::agent(); }\n"),
        ("node_modules/x/y.rs", "fn a() { let _ = ureq::agent(); }\n"),
        (
            "app/src-tauri/gen/x.rs",
            "fn a() { let _ = ureq::agent(); }\n",
        ),
    ]);
    assert!(forbidden_uses(dir.path(), &[]).is_empty());
}

#[test]
fn only_rust_files_are_read() {
    let dir = tree(&[
        ("README.md", "call ureq::get( and see\n"),
        ("notes.txt", "ureq::agent("),
    ]);
    assert!(forbidden_uses(dir.path(), &[]).is_empty());
}

#[test]
fn a_finding_is_reported_relative_to_the_workspace() {
    let dir = tree(&[(
        "crates/app/src/lib.rs",
        "fn a() { let _ = ureq::agent(); }\n",
    )]);
    let found = forbidden_uses(dir.path(), &[]);
    let shown = Path::new("crates").join("app").join("src").join("lib.rs");
    assert!(
        found[0].starts_with(&format!("{}:1:", shown.display())),
        "{found:#?}"
    );
}

#[test]
fn every_top_level_folder_is_searched_not_only_cmd_and_crates() {
    let dir = tree(&[
        (
            "server/crates/x/src/lib.rs",
            "fn a() { let _ = ureq::agent(); }\n",
        ),
        ("src/main.rs", "fn a() { let _ = ureq::agent(); }\n"),
    ]);
    assert_eq!(forbidden_uses(dir.path(), &[]).len(), 2);
}

#[test]
fn a_missing_workspace_has_no_findings_rather_than_a_panic() {
    let dir = tempfile::tempdir().unwrap();
    assert!(forbidden_uses(&dir.path().join("absent"), &[]).is_empty());
}
