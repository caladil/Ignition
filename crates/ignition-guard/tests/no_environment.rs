//! The guard holds itself to its own rule: its list is digests, never names.

#[test]
fn the_guard_names_nothing_of_the_maintainers_environment() {
    let found = ignition_guard::slips(std::path::Path::new(env!("CARGO_MANIFEST_DIR")));
    assert!(
        found.is_empty(),
        "names of the maintainer's environment:\n{}",
        found.join("\n")
    );
}
