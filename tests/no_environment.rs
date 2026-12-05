//! What Ignition publishes is mechanism only (ADR-004): a name of the
//! maintainer's environment in anything the public mirror carries from the
//! root crate fails the build before it can get there.

use std::path::Path;

#[test]
fn the_root_crate_names_nothing_of_the_maintainers_environment() {
    let root = Path::new(env!("CARGO_MANIFEST_DIR"));
    let mut found = Vec::new();
    for published in ["src", "tests", "examples", "Cargo.toml", "README-public.md"] {
        found.extend(ignition_guard::slips(&root.join(published)));
    }
    assert!(
        found.is_empty(),
        "names of the maintainer's environment:\n{}",
        found.join("\n")
    );
}
