//! The build rule as a function a consuming workspace's own test calls
//! (ADR-004 §3.2): nothing but this crate makes a TLS config, names a rustls
//! provider or builds an HTTP agent. Anywhere else, ureq's own default would
//! quietly pick `ring` and a classical key exchange, and rustls's `builder()`
//! would panic with two providers compiled in.

use std::path::{Path, PathBuf};

/// What only `ignition-tls` may write, and why.
const FORBIDDEN: &[(&str, &str)] = &[
    (
        "crypto::ring::default_provider",
        "names ring's provider: classical key exchange only",
    ),
    (
        "crypto::aws_lc_rs::default_provider",
        "names a provider: take ignition_tls::provider",
    ),
    (
        "ClientConfig::builder()",
        "panics with two providers; take ignition_tls::client",
    ),
    (
        "ServerConfig::builder()",
        "panics with two providers; take ignition_tls::server",
    ),
    (
        "ClientConfig::builder_with_provider",
        "makes a TLS config: take ignition_tls::client",
    ),
    (
        "ServerConfig::builder_with_provider",
        "makes a TLS config: take ignition_tls::server",
    ),
    (
        "AgentBuilder::new()",
        "ureq's default TLS is ring's: take ignition_tls::agent",
    ),
    (
        "ureq::agent(",
        "ureq's default TLS is ring's: take ignition_tls::agent",
    ),
    (
        "ureq::get(",
        "ureq's default agent uses ring: take ignition_tls::agent",
    ),
    (
        "ureq::post(",
        "ureq's default agent uses ring: take ignition_tls::agent",
    ),
    (
        "ureq::put(",
        "ureq's default agent uses ring: take ignition_tls::agent",
    ),
    (
        "ureq::delete(",
        "ureq's default agent uses ring: take ignition_tls::agent",
    ),
    (
        "ureq::request(",
        "ureq's default agent uses ring: take ignition_tls::agent",
    ),
    (
        "reqwest::Client::new(",
        "reqwest picks its own TLS: build it with use_preconfigured_tls(ignition_tls::client)",
    ),
    (
        "reqwest::blocking::Client::new(",
        "reqwest picks its own TLS: build it with use_preconfigured_tls(ignition_tls::client)",
    ),
];

/// Folders never searched: build output, version control, vendored packages
/// and generated code.
const SKIPPED: &[&str] = &["target", ".git", "node_modules", "gen"];

/// Every line of Rust under `workspace`, outside the `allowed` folders, that
/// makes a TLS config, names a rustls provider or builds an HTTP agent, as
/// `relative/path.rs:line: `pattern` why`. Empty means the rule holds.
///
/// Call it from a test of the consuming workspace's own and assert it is
/// empty; pass as `allowed` any folder of that workspace that legitimately
/// builds TLS (a test's deliberately classical peer, an adapter of its own).
/// A line's text after `//` is a comment and is not searched. `target`,
/// `.git`, `node_modules` and `gen` folders are skipped, and only `.rs` files
/// are read. A workspace that can't be read has no findings.
#[must_use]
pub fn forbidden_uses(workspace: &Path, allowed: &[&Path]) -> Vec<String> {
    let root = canonical(workspace);
    let allowed: Vec<PathBuf> = allowed.iter().map(|p| canonical(p)).collect();
    let mut files = Vec::new();
    rust_files(&root, &mut files);
    files.sort();
    let mut found = Vec::new();
    for file in files {
        if allowed.iter().any(|a| file.starts_with(a)) {
            continue;
        }
        let Ok(text) = std::fs::read_to_string(&file) else {
            continue;
        };
        for (number, line) in text.lines().enumerate() {
            let code = line.split("//").next().unwrap_or("");
            for (pattern, why) in FORBIDDEN {
                if code.contains(pattern) {
                    found.push(format!(
                        "{}:{}: `{pattern}` {why}",
                        file.strip_prefix(&root).unwrap_or(&file).display(),
                        number + 1
                    ));
                }
            }
        }
    }
    found
}

/// The path with `..` resolved, so an allowed folder and the files found
/// compare by component; the path as given if it doesn't exist.
fn canonical(path: &Path) -> PathBuf {
    std::fs::canonicalize(path).unwrap_or_else(|_| path.to_path_buf())
}

fn rust_files(dir: &Path, out: &mut Vec<PathBuf>) {
    let Ok(entries) = std::fs::read_dir(dir) else {
        return;
    };
    for entry in entries.flatten() {
        let path = entry.path();
        let name = entry.file_name();
        if path.is_dir() {
            if SKIPPED.iter().any(|s| name == *s) {
                continue;
            }
            rust_files(&path, out);
        } else if path.extension().is_some_and(|e| e == "rs") {
            out.push(path);
        }
    }
}
