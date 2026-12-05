//! The workspace's own build check (ADR-004 §4): what Ignition publishes is
//! mechanism only, never a name of the maintainer's environment — his domain,
//! his machines, his user folder, his drive. A test in every published crate
//! calls [`slips`] on its own source, so a slip fails `cargo test` before it
//! can reach the public mirror.
//!
//! The names are held as SHA-256 digests of their normalized text, never as
//! the text, because the list itself is published: a list of the names in
//! plain text would be the very slip it guards against. The digests keep the
//! names out of the source; they are not a secret against someone who guesses
//! a name and hashes it, and they don't need to be (none of the names is a
//! credential).
//!
//! A name is matched in any letter case, with either slash, and in the
//! doubled-backslash form a Rust string literal writes a Windows path in.

use std::collections::BTreeSet;
use std::path::Path;

use sha2::{Digest as _, Sha256};

/// One forbidden name: the length of its normalized text in bytes and the
/// SHA-256 of that text.
#[derive(Debug, Clone, PartialEq, Eq, PartialOrd, Ord)]
pub struct Forbidden {
    len: usize,
    digest: [u8; 32],
}

impl Forbidden {
    /// The entry for `word`, normalized as the scanned text is.
    #[must_use]
    pub fn of(word: &str) -> Self {
        let text = normalize(word);
        Self {
            len: text.len(),
            digest: Sha256::digest(text.as_bytes()).into(),
        }
    }

    /// An entry from its length and lowercase hex digest, or `None` if the
    /// hex is not 64 hex digits or the length is zero.
    #[must_use]
    pub fn from_hex(len: usize, hex: &str) -> Option<Self> {
        if len == 0 || hex.len() != 64 {
            return None;
        }
        let mut digest = [0u8; 32];
        for (i, byte) in digest.iter_mut().enumerate() {
            *byte = u8::from_str_radix(hex.get(i * 2..i * 2 + 2)?, 16).ok()?;
        }
        Some(Self { len, digest })
    }
}

/// The maintainer's environment, as `(length, sha256)` of each normalized
/// name. Adding a name: hash its lowercase text (backslashes single, slashes
/// as backslashes) and add the pair; the ignored test
/// `the_list_names_exactly_the_given_words` proves a list against the words.
const ENVIRONMENT: &[(usize, &str)] = &[
    (
        6,
        "c00ef2f554d212d3e38450745a066c2dbd103eb7213ddec50d5cf20aa928d076",
    ),
    (
        8,
        "ffb1d8b25959edfa4f114e74fe4df566eac25a1e0752522d362b7e5aef99ba65",
    ),
    (
        6,
        "d2c5e42368de0df66edb7c2ba8d867e17c05738ed46f8be72088be97408e1142",
    ),
    (
        7,
        "6c296fde55b852788be0818c74fc20be7554d5fede6bbd3d421965755dd3d0c1",
    ),
    (
        5,
        "d84eb704f21b4311c7891890b06725f7d37354416e723ee667b6aa5de3206e5d",
    ),
    (
        5,
        "de1852ba7845249050204331a5fc7860391c30409104c1d604e624498ad624d1",
    ),
    (
        6,
        "ebc8c460379294ef2e15a951d6940c40c2f265ed6b9fa28d96f32cac10a568bc",
    ),
    (
        11,
        "8040a4b1f7c55ca08819543bef752504c4248ba771f1bb105ea7a504b6425672",
    ),
];

/// The built-in list. An entry that doesn't parse is left out; the unit test
/// `every_entry_of_the_list_parses_and_none_repeats` fails the build if one
/// ever doesn't.
#[must_use]
pub fn environment() -> Vec<Forbidden> {
    ENVIRONMENT
        .iter()
        .filter_map(|(len, hex)| Forbidden::from_hex(*len, hex))
        .collect()
}

/// Every place under `path` (a file or a directory, recursively; `target` and
/// `.git` skipped) that names the maintainer's environment, as
/// `relative/path:line: <the text>`. Empty is clean.
#[must_use]
pub fn slips(path: &Path) -> Vec<String> {
    slips_of(path, &environment())
}

/// [`slips`] against a given list, for the guard's own tests.
#[must_use]
pub fn slips_of(path: &Path, words: &[Forbidden]) -> Vec<String> {
    let lengths: BTreeSet<usize> = words.iter().map(|w| w.len).collect();
    let mut files = Vec::new();
    collect(path, &mut files);
    files.sort();
    let mut found = Vec::new();
    for file in files {
        let Ok(bytes) = std::fs::read(&file) else {
            found.push(format!("{}: could not be read", shown(path, &file)));
            continue;
        };
        let text = String::from_utf8_lossy(&bytes);
        for (number, line) in text.lines().enumerate() {
            let normal = normalize(line);
            for &len in &lengths {
                for window in normal.as_bytes().windows(len) {
                    let digest: [u8; 32] = Sha256::digest(window).into();
                    if words.iter().any(|w| w.len == len && w.digest == digest) {
                        found.push(format!(
                            "{}:{}: `{}`",
                            shown(path, &file),
                            number + 1,
                            String::from_utf8_lossy(window)
                        ));
                    }
                }
            }
        }
    }
    found
}

/// Lowercase, a doubled backslash single, and a slash a backslash.
fn normalize(text: &str) -> String {
    text.to_ascii_lowercase()
        .replace("\\\\", "\\")
        .replace('/', "\\")
}

fn collect(path: &Path, out: &mut Vec<std::path::PathBuf>) {
    if path.is_file() {
        out.push(path.to_path_buf());
        return;
    }
    let Ok(entries) = std::fs::read_dir(path) else {
        return;
    };
    for entry in entries.flatten() {
        let child = entry.path();
        let name = entry.file_name();
        if child.is_dir() {
            if name == "target" || name == ".git" {
                continue;
            }
            collect(&child, out);
        } else {
            out.push(child);
        }
    }
}

fn shown(root: &Path, file: &Path) -> String {
    match file.strip_prefix(root) {
        Ok(rel) if !rel.as_os_str().is_empty() => rel.display().to_string(),
        _ => file.file_name().map_or_else(
            || file.display().to_string(),
            |n| n.to_string_lossy().into_owned(),
        ),
    }
}

#[cfg(test)]
#[allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]
mod tests {
    use super::*;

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
    fn a_clean_tree_has_no_slips() {
        let dir = tree(&[
            ("src/lib.rs", "pub fn f() {}\n"),
            ("Cargo.toml", "[package]\n"),
        ]);
        assert!(slips_of(dir.path(), &[Forbidden::of("example-host")]).is_empty());
    }

    #[test]
    fn a_name_is_found_with_its_file_and_line() {
        let dir = tree(&[(
            "src/lib.rs",
            "fn a() {}\nconst H: &str = \"example-host.test\";\n",
        )]);
        let found = slips_of(dir.path(), &[Forbidden::of("example-host")]);
        assert_eq!(found.len(), 1, "{found:#?}");
        assert!(
            found[0].starts_with(&format!("src{}lib.rs:2:", std::path::MAIN_SEPARATOR)),
            "{found:#?}"
        );
        assert!(found[0].contains("example-host"));
    }

    #[test]
    fn a_name_is_found_in_any_letter_case() {
        let dir = tree(&[("a.rs", "// EXAMPLE-Host\n")]);
        assert_eq!(
            slips_of(dir.path(), &[Forbidden::of("example-host")]).len(),
            1
        );
    }

    #[test]
    fn a_name_is_found_in_comments_too() {
        let dir = tree(&[("a.rs", "/// proven on example-host\n")]);
        assert_eq!(
            slips_of(dir.path(), &[Forbidden::of("example-host")]).len(),
            1
        );
    }

    #[test]
    fn a_path_is_found_with_either_slash_and_as_an_escaped_literal() {
        let word = Forbidden::of("x:\\work");
        for text in [
            "x:\\work\\a",
            "X:/Work/a",
            "\"X:\\\\Work\\\\a\"",
            "x:\\\\work",
        ] {
            let dir = tree(&[("a.rs", text)]);
            assert_eq!(
                slips_of(dir.path(), std::slice::from_ref(&word)).len(),
                1,
                "{text:?}"
            );
        }
    }

    #[test]
    fn every_file_kind_is_scanned_not_only_rust() {
        let dir = tree(&[
            ("Cargo.toml", "# built on example-host\n"),
            ("README.md", "example-host\n"),
        ]);
        assert_eq!(
            slips_of(dir.path(), &[Forbidden::of("example-host")]).len(),
            2
        );
    }

    #[test]
    fn target_and_git_are_skipped() {
        let dir = tree(&[
            ("target/debug/x.rs", "example-host"),
            (".git/config", "example-host"),
        ]);
        assert!(slips_of(dir.path(), &[Forbidden::of("example-host")]).is_empty());
    }

    #[test]
    fn a_single_file_can_be_scanned() {
        let dir = tree(&[("Cargo.toml", "example-host\n")]);
        let found = slips_of(
            &dir.path().join("Cargo.toml"),
            &[Forbidden::of("example-host")],
        );
        assert_eq!(found, vec!["Cargo.toml:1: `example-host`".to_owned()]);
    }

    #[test]
    fn two_names_on_one_line_are_two_slips() {
        let dir = tree(&[("a.rs", "alpha-one and beta-two\n")]);
        let words = [Forbidden::of("alpha-one"), Forbidden::of("beta-two")];
        assert_eq!(slips_of(dir.path(), &words).len(), 2);
    }

    #[test]
    fn a_digest_of_the_name_is_not_the_name() {
        let word = Forbidden::of("example-host");
        let hex: String = word.digest.iter().map(|b| format!("{b:02x}")).collect();
        let dir = tree(&[("a.rs", &format!("({}, \"{hex}\")\n", word.len))]);
        assert!(slips_of(dir.path(), &[word]).is_empty());
    }

    #[test]
    fn from_hex_refuses_what_is_not_a_digest() {
        assert!(Forbidden::from_hex(0, &"0".repeat(64)).is_none());
        assert!(Forbidden::from_hex(3, "abcd").is_none());
        assert!(Forbidden::from_hex(3, &"zz".repeat(32)).is_none());
        assert_eq!(
            Forbidden::from_hex(
                12,
                "4a2ab5bcdba5fbb3a8ff30f0ef59ffcfd7a0bcbd4d8e2d45ea2fbd25d0a2ba50"
            )
            .map(|f| f.len),
            Some(12)
        );
    }

    #[test]
    fn every_entry_of_the_list_parses_and_none_repeats() {
        let list = environment();
        assert_eq!(list.len(), ENVIRONMENT.len(), "an entry doesn't parse");
        let unique: BTreeSet<_> = list.iter().collect();
        assert_eq!(unique.len(), list.len(), "an entry repeats");
        assert!(list.len() >= 8);
    }

    /// Proves the published digests are the names they stand for, without the
    /// names being in the source: set `IGNITION_GUARD_WORDS` to the names,
    /// comma-separated, and run with `--ignored`.
    #[test]
    #[ignore = "needs the names: set IGNITION_GUARD_WORDS"]
    fn the_list_names_exactly_the_given_words() {
        let given = std::env::var("IGNITION_GUARD_WORDS").expect("set IGNITION_GUARD_WORDS");
        let words: BTreeSet<Forbidden> = given
            .split(',')
            .map(str::trim)
            .filter(|w| !w.is_empty())
            .map(Forbidden::of)
            .collect();
        let list: BTreeSet<Forbidden> = environment().into_iter().collect();
        assert_eq!(words, list);
    }
}
