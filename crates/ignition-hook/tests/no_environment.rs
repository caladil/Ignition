//! What this crate publishes is mechanism only (ADR-004): a name of the
//! maintainer's environment anywhere in it, its PowerShell module, schema and
//! packaging recipe included, fails the build before it can reach the public
//! mirror.

#[test]
fn this_crate_names_nothing_of_the_maintainers_environment() {
    let found = ignition_guard::slips(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    assert!(
        found.is_empty(),
        "names of the maintainer's environment:\n{}",
        found.join("\n")
    );
}
