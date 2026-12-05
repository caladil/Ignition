//! Both directions against the official Go age 1.4 (ADR-004):
//! the second implementation our unaudited Rust path is trusted through.
//! Throwaway keys only. Needs Go age: point `GO_AGE_DIR` at the folder holding
//! `age.exe` and `age-keygen.exe`, then
//! `cargo test -p ignition-age --test go_age -- --ignored`.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use std::path::{Path, PathBuf};
use std::process::Command;

use age::secrecy::ExposeSecret as _;
use ignition_age::{Kind, decrypt, encrypt, file_kind};

fn go(tool: &str) -> PathBuf {
    let dir = std::env::var("GO_AGE_DIR").expect("set GO_AGE_DIR to Go age 1.4's folder");
    let exe = Path::new(&dir).join(if cfg!(windows) {
        format!("{tool}.exe")
    } else {
        tool.to_owned()
    });
    assert!(exe.is_file(), "{} isn't there", exe.display());
    exe
}

fn go_age(args: &[&str]) -> std::process::Output {
    let out = Command::new(go("age")).args(args).output().unwrap();
    assert!(
        out.status.success(),
        "age {args:?}: {}",
        String::from_utf8_lossy(&out.stderr)
    );
    out
}

const PLAIN: &[u8] = b"SQLite format 3\0 a backup, across two implementations";

#[test]
#[ignore = "needs Go age 1.4: set GO_AGE_DIR"]
fn go_age_is_1_4() {
    let out = Command::new(go("age")).arg("--version").output().unwrap();
    assert_eq!(String::from_utf8_lossy(&out.stdout).trim(), "v1.4.0");
}

#[test]
#[ignore = "needs Go age 1.4: set GO_AGE_DIR"]
fn our_post_quantum_backup_opens_with_go_age() {
    let d = tempfile::tempdir().unwrap();
    let id = age::pq::Identity::generate();
    let file = d.path().join("backup.age");
    let mut out = Vec::new();
    encrypt(&id.to_public().to_string(), &mut &PLAIN[..], &mut out).unwrap();
    std::fs::write(&file, &out).unwrap();
    let key = d.path().join("key.txt");
    std::fs::write(&key, format!("{}\n", id.to_string().expose_secret())).unwrap();
    let opened = go_age(&["-d", "-i", key.to_str().unwrap(), file.to_str().unwrap()]);
    assert_eq!(opened.stdout, PLAIN);
}

#[test]
#[ignore = "needs Go age 1.4: set GO_AGE_DIR"]
fn go_ages_post_quantum_file_opens_with_ours() {
    let d = tempfile::tempdir().unwrap();
    let key = d.path().join("key.txt");
    let made = Command::new(go("age-keygen"))
        .args(["-o", key.to_str().unwrap()])
        .output()
        .unwrap();
    assert!(
        made.status.success(),
        "{}",
        String::from_utf8_lossy(&made.stderr)
    );
    let text = std::fs::read_to_string(&key).unwrap();
    let identity = text
        .lines()
        .find(|l| l.starts_with("AGE-SECRET-KEY-"))
        .unwrap()
        .to_owned();
    assert!(
        identity.starts_with("AGE-SECRET-KEY-PQ-1"),
        "Go age 1.4's keygen is post-quantum by default"
    );
    let recipient = text
        .lines()
        .find_map(|l| l.strip_prefix("# public key: "))
        .unwrap()
        .to_owned();
    let plain = d.path().join("plain.bin");
    std::fs::write(&plain, PLAIN).unwrap();
    let file = d.path().join("go.age");
    go_age(&[
        "-r",
        &recipient,
        "-o",
        file.to_str().unwrap(),
        plain.to_str().unwrap(),
    ]);
    let bytes = std::fs::read(&file).unwrap();
    assert_eq!(
        file_kind(&bytes).unwrap(),
        Kind::PostQuantum,
        "our header reading agrees with Go age's file"
    );
    let mut out = Vec::new();
    decrypt(&identity, &bytes[..], &mut out).unwrap();
    assert_eq!(out, PLAIN);
}

#[test]
#[ignore = "needs Go age 1.4: set GO_AGE_DIR"]
#[allow(deprecated)]
fn classical_backups_still_cross_both_ways() {
    let d = tempfile::tempdir().unwrap();
    let id = age::x25519::Identity::generate();
    let key = d.path().join("key.txt");
    std::fs::write(&key, format!("{}\n", id.to_string().expose_secret())).unwrap();
    // Ours to Go's.
    let file = d.path().join("ours.age");
    let mut out = Vec::new();
    encrypt(&id.to_public().to_string(), &mut &PLAIN[..], &mut out).unwrap();
    std::fs::write(&file, &out).unwrap();
    assert_eq!(
        go_age(&["-d", "-i", key.to_str().unwrap(), file.to_str().unwrap()]).stdout,
        PLAIN
    );
    // Go's to ours.
    let plain = d.path().join("plain.bin");
    std::fs::write(&plain, PLAIN).unwrap();
    let theirs = d.path().join("go.age");
    go_age(&[
        "-r",
        &id.to_public().to_string(),
        "-o",
        theirs.to_str().unwrap(),
        plain.to_str().unwrap(),
    ]);
    let bytes = std::fs::read(&theirs).unwrap();
    assert_eq!(file_kind(&bytes).unwrap(), Kind::Classical);
    let mut back = Vec::new();
    decrypt(id.to_string().expose_secret(), &bytes[..], &mut back).unwrap();
    assert_eq!(back, PLAIN);
}

#[test]
#[ignore = "needs Go age 1.4: set GO_AGE_DIR"]
fn a_large_post_quantum_backup_crosses_both_ways() {
    let d = tempfile::tempdir().unwrap();
    let id = age::pq::Identity::generate();
    let plain: Vec<u8> = (0..5_000_000u32)
        .map(|i| (i.wrapping_mul(2_654_435_761) >> 24) as u8)
        .collect();
    let key = d.path().join("key.txt");
    std::fs::write(&key, format!("{}\n", id.to_string().expose_secret())).unwrap();
    let file = d.path().join("ours.age");
    let mut out = Vec::new();
    encrypt(&id.to_public().to_string(), &mut &plain[..], &mut out).unwrap();
    std::fs::write(&file, &out).unwrap();
    assert!(
        go_age(&["-d", "-i", key.to_str().unwrap(), file.to_str().unwrap()]).stdout == plain,
        "Go age opens our 5 MB file"
    );
    let src = d.path().join("plain.bin");
    std::fs::write(&src, &plain).unwrap();
    let theirs = d.path().join("go.age");
    go_age(&[
        "-r",
        &id.to_public().to_string(),
        "-o",
        theirs.to_str().unwrap(),
        src.to_str().unwrap(),
    ]);
    let mut back = Vec::new();
    decrypt(
        id.to_string().expose_secret(),
        &std::fs::read(&theirs).unwrap()[..],
        &mut back,
    )
    .unwrap();
    assert!(back == plain, "we open Go age's 5 MB file");
}
