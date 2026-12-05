//! A backup encrypted to a classical or a post-quantum age key, opened again,
//! and told apart by its header (ADR-004). Every refusal has its test.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use age::secrecy::ExposeSecret as _;
use ignition_age::{Error, Kind, decrypt, encrypt, file_kind, fingerprint, recipient_kind};

#[allow(deprecated)]
fn classical() -> (String, String) {
    let id = age::x25519::Identity::generate();
    (
        id.to_string().expose_secret().to_owned(),
        id.to_public().to_string(),
    )
}

fn post_quantum() -> (String, String) {
    let id = age::pq::Identity::generate();
    (
        id.to_string().expose_secret().to_owned(),
        id.to_public().to_string(),
    )
}

fn sealed(recipient: &str, plain: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    encrypt(recipient, &mut &plain[..], &mut out).unwrap();
    out
}

fn opened(identity: &str, file: &[u8]) -> Result<Vec<u8>, Error> {
    let mut out = Vec::new();
    decrypt(identity, file, &mut out)?;
    Ok(out)
}

const PLAIN: &[u8] = b"SQLite format 3\0 a backup of someone's medical data";

// --- round trips ----------------------------------------------------------------

#[test]
fn a_post_quantum_backup_opens_with_its_key() {
    let (identity, recipient) = post_quantum();
    assert!(recipient.starts_with("age1pq1"));
    assert_eq!(
        opened(&identity, &sealed(&recipient, PLAIN)).unwrap(),
        PLAIN
    );
}

#[test]
fn a_classical_backup_still_opens_with_its_key() {
    let (identity, recipient) = classical();
    assert_eq!(
        opened(&identity, &sealed(&recipient, PLAIN)).unwrap(),
        PLAIN
    );
}

#[test]
fn a_large_backup_round_trips() {
    let (identity, recipient) = post_quantum();
    let plain: Vec<u8> = (0..3_000_000u32).map(|i| (i % 251) as u8).collect();
    assert_eq!(
        opened(&identity, &sealed(&recipient, &plain)).unwrap(),
        plain
    );
}

#[test]
fn an_empty_backup_round_trips() {
    let (identity, recipient) = post_quantum();
    assert_eq!(opened(&identity, &sealed(&recipient, b"")).unwrap(), b"");
}

#[test]
fn two_encryptions_of_one_backup_differ() {
    let (_, recipient) = post_quantum();
    assert_ne!(sealed(&recipient, PLAIN), sealed(&recipient, PLAIN));
}

// --- telling them apart -------------------------------------------------------------

#[test]
fn a_files_header_says_which_kind_it_is() {
    let (_, pq) = post_quantum();
    let (_, x) = classical();
    assert_eq!(file_kind(&sealed(&pq, PLAIN)).unwrap(), Kind::PostQuantum);
    assert_eq!(file_kind(&sealed(&x, PLAIN)).unwrap(), Kind::Classical);
}

#[test]
fn a_recipient_says_which_kind_it_is() {
    let (_, pq) = post_quantum();
    let (_, x) = classical();
    assert_eq!(recipient_kind(&pq).unwrap(), Kind::PostQuantum);
    assert_eq!(recipient_kind(&x).unwrap(), Kind::Classical);
    assert_eq!(
        recipient_kind(&format!("  {pq}\n")).unwrap(),
        Kind::PostQuantum,
        "surrounding whitespace is ignored"
    );
}

#[test]
fn a_header_that_isnt_ages_is_refused() {
    assert!(matches!(
        file_kind(b"SQLite format 3\0"),
        Err(Error::NotAge)
    ));
    assert!(matches!(file_kind(b""), Err(Error::NotAge)));
}

#[test]
fn ages_grease_stanzas_are_ignored_as_age_means_them_to_be() {
    let header = b"age-encryption.org/v1\n-> 8l!-grease Ln 2\nc29tZQ\n-> mlkem768x25519 abc\nZGVm\n--- AAAA\n";
    assert_eq!(file_kind(header).unwrap(), Kind::PostQuantum);
    let only_grease = b"age-encryption.org/v1\n-> x-grease\n\n--- AAAA\n";
    assert!(
        matches!(file_kind(only_grease), Err(Error::Truncated)),
        "grease alone names no kind"
    );
}

#[test]
fn a_header_with_both_kinds_is_refused() {
    let header =
        b"age-encryption.org/v1\n-> X25519 abc\nZGVm\n-> mlkem768x25519 abc\nZGVm\n--- AAAA\n";
    assert!(matches!(file_kind(header), Err(Error::UnknownStanza(_))));
}

#[test]
fn a_header_with_another_stanza_is_refused_not_guessed() {
    let header = b"age-encryption.org/v1\n-> scrypt c2FsdA 18\nYmFzZTY0\n--- AAAA\n";
    assert!(matches!(file_kind(header), Err(Error::UnknownStanza(t)) if t == "scrypt"));
}

#[test]
fn a_truncated_header_is_refused() {
    let (_, pq) = post_quantum();
    let file = sealed(&pq, PLAIN);
    assert!(matches!(
        file_kind(&file[..30]),
        Err(Error::NotAge | Error::Truncated)
    ));
}

// --- refusals ---------------------------------------------------------------------

#[test]
fn the_wrong_key_is_refused() {
    let (_, recipient) = post_quantum();
    let (other, _) = post_quantum();
    assert!(matches!(
        opened(&other, &sealed(&recipient, PLAIN)),
        Err(Error::Decrypt(_))
    ));
}

#[test]
fn a_classical_key_doesnt_open_a_post_quantum_backup() {
    let (_, pq) = post_quantum();
    let (x_identity, _) = classical();
    assert!(matches!(
        opened(&x_identity, &sealed(&pq, PLAIN)),
        Err(Error::Decrypt(_))
    ));
}

#[test]
fn every_flipped_byte_is_refused_never_misread() {
    let (identity, recipient) = post_quantum();
    let file = sealed(&recipient, PLAIN);
    for i in (0..file.len()).step_by(7) {
        let mut bad = file.clone();
        bad[i] ^= 0x01;
        match opened(&identity, &bad) {
            Err(_) => {}
            Ok(p) => panic!("byte {i} flipped, yet it opened as {} bytes", p.len()),
        }
    }
}

#[test]
fn every_truncation_is_refused() {
    let (identity, recipient) = post_quantum();
    let file = sealed(&recipient, PLAIN);
    for cut in (0..file.len()).step_by(11) {
        assert!(
            opened(&identity, &file[..cut]).is_err(),
            "cut at {cut} of {}",
            file.len()
        );
    }
}

#[test]
fn a_bad_recipient_is_refused() {
    for bad in [
        "",
        "age1",
        "not a key",
        "AGE-SECRET-KEY-1QQQ",
        "age1pq1short",
    ] {
        assert!(
            matches!(recipient_kind(bad), Err(Error::Recipient(_))),
            "{bad:?}"
        );
        let mut out = Vec::new();
        assert!(
            matches!(
                encrypt(bad, &mut &PLAIN[..], &mut out),
                Err(Error::Recipient(_))
            ),
            "{bad:?}"
        );
        assert!(out.is_empty(), "nothing is written for a refused recipient");
    }
}

#[test]
fn a_bad_identity_is_refused() {
    let (_, recipient) = post_quantum();
    let file = sealed(&recipient, PLAIN);
    for bad in ["", "AGE-SECRET-KEY-PQ-1nope", "age1pq1…"] {
        assert!(
            matches!(opened(bad, &file), Err(Error::Identity)),
            "{bad:?}"
        );
    }
}

#[test]
fn a_secret_key_never_appears_in_an_error() {
    let (identity, recipient) = post_quantum();
    let (other, _) = post_quantum();
    let e = opened(&other, &sealed(&recipient, PLAIN)).unwrap_err();
    let text = format!("{e} {e:?}");
    assert!(
        !text.contains(&other) && !text.contains(&identity),
        "{text}"
    );
}

// --- the fingerprint -------------------------------------------------------------------

#[test]
fn a_recipients_fingerprint_is_its_sha256_and_ignores_whitespace() {
    let (_, r) = post_quantum();
    let f = fingerprint(&r);
    assert_eq!(f.len(), 64);
    assert!(
        f.bytes()
            .all(|b| b.is_ascii_hexdigit() && !b.is_ascii_uppercase())
    );
    assert_eq!(fingerprint(&format!("{r}\n")), f);
    assert_ne!(fingerprint(&post_quantum().1), f);
}
