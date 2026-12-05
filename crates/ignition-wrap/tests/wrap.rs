//! What a wrap, a key and a self-lock must do, and every way each is refused.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use ignition_wrap::{
    self as wrap, Error, KeyId, PUBLIC_KEY_LEN, PublicKey, SELF_LOCK_LEN, Seed, WRAP_LEN,
};

const INFO: &[u8] = b"example/v2/join";
const AAD: &[u8] = b"example/v2/join\nkey=k1\nrecipient=r1";

fn seed(n: u32) -> Seed {
    Seed::from_bytes(bytes32(&format!("seed/{n}")))
}

fn key() -> [u8; 32] {
    bytes32("the key")
}

fn a_wrap() -> (Seed, Vec<u8>) {
    let s = seed(1);
    let w = wrap::wrap_with_randomness(&s.public_key(), INFO, AAD, &key(), &bytes64("enc"))
        .expect("wraps");
    (s, w)
}

// --- keys ---

#[test]
fn a_seed_makes_the_same_public_key_every_time() {
    assert_eq!(seed(1).public_key(), seed(1).public_key());
    assert_ne!(seed(1).public_key(), seed(2).public_key());
    assert_eq!(seed(1).public_key().as_bytes().len(), PUBLIC_KEY_LEN);
}

#[test]
fn generated_seeds_differ() {
    let a = Seed::generate().expect("random");
    let b = Seed::generate().expect("random");
    assert_ne!(a.as_bytes(), b.as_bytes());
}

#[test]
fn a_key_id_is_x1_and_the_base64url_sha256_of_the_public_key() {
    use sha2::Digest as _;
    let pk = seed(1).public_key();
    let id = pk.id();
    let want: [u8; 32] = sha2::Sha256::digest(pk.as_bytes()).into();
    assert_eq!(id.as_bytes(), &want);
    let text = id.to_string();
    assert_eq!(text.len(), 46);
    assert!(text.starts_with("x1."));
    assert_eq!(&text[3..], wrap::to_text(&want));
    assert!(
        text[3..].bytes().all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_'),
        "{text}"
    );
}

#[test]
fn a_key_id_reads_back_and_refuses_anything_else() {
    let id = seed(1).public_key().id();
    assert_eq!(id.to_string().parse::<KeyId>(), Ok(id));
    let good = id.to_string();
    for bad in [
        String::new(),
        "x1.".to_owned(),
        good.replacen("x1.", "x2.", 1),
        good.replacen("x1.", "", 1),
        good[..45].to_owned(),
        format!("{good}A"),
        format!("{}=", &good[..45]),
        good.replace(&good[3..4], "+"),
        good.to_uppercase(),
        format!(" {good}"),
    ] {
        assert_eq!(bad.parse::<KeyId>(), Err(Error::Malformed), "{bad:?}");
    }
}

#[test]
fn a_public_key_reads_back_from_its_bytes() {
    let pk = seed(1).public_key();
    assert_eq!(PublicKey::from_bytes(pk.as_bytes()), Ok(pk));
}

#[test]
fn a_public_key_of_the_wrong_length_is_malformed() {
    let pk = seed(1).public_key();
    for n in [0, 32, 1184, 1215, 1217, 2432] {
        let mut b = pk.as_bytes().to_vec();
        b.resize(n, 7);
        assert_eq!(PublicKey::from_bytes(&b), Err(Error::Malformed), "{n} bytes");
    }
}

#[test]
fn a_public_key_with_a_low_order_x25519_half_is_refused_as_weak() {
    let pk = seed(1).public_key();
    for (i, point) in low_order_points().iter().enumerate() {
        let mut b = pk.as_bytes().to_vec();
        b[PK_X25519].copy_from_slice(point);
        assert_eq!(PublicKey::from_bytes(&b), Err(Error::WeakKey), "point {i}");
        // With the top bit set too: X25519 ignores it, so must the check.
        b[PK_X25519.end - 1] |= 0x80;
        assert_eq!(PublicKey::from_bytes(&b), Err(Error::WeakKey), "point {i}, top bit");
    }
}

#[test]
fn a_public_key_whose_ml_kem_half_is_out_of_range_is_malformed() {
    // ML-KEM's encapsulation key check (FIPS 203 §7.2): a coefficient of
    // 0xFFF is >= q, so the key is refused.
    let mut b = seed(1).public_key().as_bytes().to_vec();
    b[0] = 0xff;
    b[1] = 0x0f;
    assert_eq!(PublicKey::from_bytes(&b), Err(Error::Malformed));
}

// --- wraps ---

#[test]
fn a_wrap_opens_with_its_seed_info_and_aad() {
    let (s, w) = a_wrap();
    assert_eq!(w.len(), WRAP_LEN);
    assert_eq!(*wrap::unwrap(&s, INFO, AAD, &w).expect("opens"), key());
}

#[test]
fn a_wrap_with_fresh_randomness_opens_too() {
    let s = seed(1);
    let w = wrap::wrap(&s.public_key(), INFO, AAD, &key()).expect("wraps");
    assert_eq!(*wrap::unwrap(&s, INFO, AAD, &w).expect("opens"), key());
}

#[test]
fn two_wraps_of_one_key_differ() {
    let pk = seed(1).public_key();
    let a = wrap::wrap(&pk, INFO, AAD, &key()).expect("wraps");
    let b = wrap::wrap(&pk, INFO, AAD, &key()).expect("wraps");
    assert_ne!(a, b);
}

#[test]
fn fixed_randomness_makes_the_same_wrap() {
    let (_, a) = a_wrap();
    let (_, b) = a_wrap();
    assert_eq!(a, b);
}

#[test]
fn a_wraps_header_names_the_suite_and_its_recipient() {
    let (s, w) = a_wrap();
    assert_eq!(&w[MAGIC], b"DKW2");
    assert_eq!(&w[SUITE], &[0x64, 0x7a, 0x00, 0x01, 0x00, 0x02]);
    assert_eq!(&w[RECIPIENT], s.public_key().id().as_bytes());
    assert_eq!(wrap::recipient(&w), Ok(s.public_key().id()));
}

#[test]
fn another_seed_is_told_the_wrap_is_not_for_it() {
    let (_, w) = a_wrap();
    assert_eq!(wrap::unwrap(&seed(2), INFO, AAD, &w).err(), Some(Error::NotForMe));
}

#[test]
fn another_aad_or_info_does_not_open() {
    let (s, w) = a_wrap();
    let other_aad = b"example/v2/join\nkey=k2\nrecipient=r1";
    assert_eq!(wrap::unwrap(&s, INFO, other_aad, &w).err(), Some(Error::NotAuthentic));
    assert_eq!(wrap::unwrap(&s, b"example/v2/unlock", AAD, &w).err(), Some(Error::NotAuthentic));
    assert_eq!(wrap::unwrap(&s, INFO, b"", &w).err(), Some(Error::NotAuthentic));
}

#[test]
fn every_flipped_byte_is_refused_with_the_right_error() {
    let (s, w) = a_wrap();
    for i in 0..WRAP_LEN {
        let mut bad = w.clone();
        bad[i] ^= 0x01;
        let got = wrap::unwrap(&s, INFO, AAD, &bad).err();
        let want = if MAGIC.contains(&i) || SUITE.contains(&i) {
            Error::UnknownVersion
        } else if RECIPIENT.contains(&i) {
            Error::NotForMe
        } else {
            // A changed encapsulation decapsulates to another secret
            // (ML-KEM's implicit rejection), so the seal doesn't open.
            Error::NotAuthentic
        };
        assert_eq!(got, Some(want), "byte {i}");
    }
}

#[test]
fn every_truncation_and_any_extension_is_malformed() {
    let (s, w) = a_wrap();
    for n in 0..WRAP_LEN {
        let got = wrap::unwrap(&s, INFO, AAD, &w[..n]).err();
        assert_eq!(got, Some(Error::Malformed), "{n} bytes");
        assert_eq!(wrap::recipient(&w[..n]).err(), Some(Error::Malformed), "{n} bytes");
    }
    let mut long = w.clone();
    long.push(0);
    assert_eq!(wrap::unwrap(&s, INFO, AAD, &long).err(), Some(Error::Malformed));
}

#[test]
fn an_unknown_magic_or_suite_is_an_unknown_version_whatever_its_length() {
    let (s, w) = a_wrap();
    let mut v3 = w.clone();
    v3[..4].copy_from_slice(b"DKW3");
    v3.push(0);
    assert_eq!(wrap::unwrap(&s, INFO, AAD, &v3).err(), Some(Error::UnknownVersion));
    let mut chacha = w.clone();
    chacha[8..10].copy_from_slice(&[0x00, 0x03]);
    assert_eq!(wrap::unwrap(&s, INFO, AAD, &chacha).err(), Some(Error::UnknownVersion));
    let mut plain_xwing_suite_other_kem = w.clone();
    plain_xwing_suite_other_kem[4..6].copy_from_slice(&[0x00, 0x20]);
    assert_eq!(
        wrap::unwrap(&s, INFO, AAD, &plain_xwing_suite_other_kem).err(),
        Some(Error::UnknownVersion)
    );
    // A v1 wrap (92 bytes, no magic) is not a v2 one.
    assert_eq!(wrap::unwrap(&s, INFO, AAD, &w[..92]).err(), Some(Error::Malformed));
}

#[test]
fn a_low_order_share_in_a_wrap_is_refused() {
    let (s, w) = a_wrap();
    for (i, point) in low_order_points().iter().enumerate() {
        let mut bad = w.clone();
        bad[ENC_X25519].copy_from_slice(point);
        assert_eq!(wrap::unwrap(&s, INFO, AAD, &bad).err(), Some(Error::Refused), "point {i}");
    }
}

// --- the self-lock ---

const SALT: &[u8] = b"example/v2/self";
const SELF_INFO: &[u8] = b"example/v2/self-lock";
const LABEL: &[u8] = b"example/v2/self/s1/c1";

#[test]
fn a_self_lock_opens_only_with_its_seed_and_label() {
    let s = seed(1);
    let l = wrap::self_lock(&s, SALT, SELF_INFO, LABEL, &key()).expect("locks");
    assert_eq!(l.len(), SELF_LOCK_LEN);
    assert_eq!(&l[..4], b"DKS2");
    assert_eq!(*wrap::self_open(&s, SALT, SELF_INFO, LABEL, &l).expect("opens"), key());
    assert_eq!(
        wrap::self_open(&seed(2), SALT, SELF_INFO, LABEL, &l).err(),
        Some(Error::NotAuthentic)
    );
    assert_eq!(
        wrap::self_open(&s, SALT, SELF_INFO, b"example/v2/self/s2/c1", &l).err(),
        Some(Error::NotAuthentic)
    );
    assert_eq!(
        wrap::self_open(&s, b"other", SELF_INFO, LABEL, &l).err(),
        Some(Error::NotAuthentic)
    );
    assert_eq!(
        wrap::self_open(&s, SALT, b"other", LABEL, &l).err(),
        Some(Error::NotAuthentic)
    );
}

#[test]
fn two_self_locks_differ_and_a_fixed_nonce_repeats() {
    let s = seed(1);
    let a = wrap::self_lock(&s, SALT, SELF_INFO, LABEL, &key()).expect("locks");
    let b = wrap::self_lock(&s, SALT, SELF_INFO, LABEL, &key()).expect("locks");
    assert_ne!(a, b);
    let n = [9u8; 12];
    assert_eq!(
        wrap::self_lock_with_nonce(&s, SALT, SELF_INFO, LABEL, &key(), &n),
        wrap::self_lock_with_nonce(&s, SALT, SELF_INFO, LABEL, &key(), &n)
    );
}

#[test]
fn a_self_lock_is_refused_byte_by_byte() {
    let s = seed(1);
    let l = wrap::self_lock(&s, SALT, SELF_INFO, LABEL, &key()).expect("locks");
    for i in 0..SELF_LOCK_LEN {
        let mut bad = l.clone();
        bad[i] ^= 0x01;
        let want = if i < 4 { Error::UnknownVersion } else { Error::NotAuthentic };
        assert_eq!(wrap::self_open(&s, SALT, SELF_INFO, LABEL, &bad).err(), Some(want), "byte {i}");
    }
    for n in 0..SELF_LOCK_LEN {
        assert_eq!(
            wrap::self_open(&s, SALT, SELF_INFO, LABEL, &l[..n]).err(),
            Some(Error::Malformed),
            "{n} bytes"
        );
    }
    // A v1 lease (60 bytes, no magic) is refused as a version, not a failed opening.
    let mut v1 = l[4..].to_vec();
    v1.truncate(60);
    assert_eq!(
        wrap::self_open(&s, SALT, SELF_INFO, LABEL, &v1).err(),
        Some(Error::UnknownVersion)
    );
}

#[test]
fn a_self_lock_is_not_a_wrap_and_a_wrap_is_not_a_self_lock() {
    let s = seed(1);
    let (_, w) = a_wrap();
    let l = wrap::self_lock(&s, SALT, SELF_INFO, LABEL, &key()).expect("locks");
    assert_eq!(wrap::unwrap(&s, INFO, AAD, &l).err(), Some(Error::UnknownVersion));
    assert_eq!(wrap::self_open(&s, SALT, SELF_INFO, LABEL, &w).err(), Some(Error::UnknownVersion));
}

// --- text ---

#[test]
fn text_is_base64url_without_padding_and_refuses_anything_else() {
    let (_, w) = a_wrap();
    let t = wrap::to_text(&w);
    assert_eq!(t.len(), 1614);
    assert!(!t.contains('=') && !t.contains('+') && !t.contains('/'));
    assert_eq!(wrap::from_text(&t), Ok(w));
    for bad in ["a", "ab=", "a+b", "a/b", "ab cd", "ab\n"] {
        assert_eq!(wrap::from_text(bad), Err(Error::Malformed), "{bad:?}");
    }
}

// --- errors ---

#[test]
fn no_error_message_carries_a_key_or_a_byte() {
    for e in [
        Error::Malformed,
        Error::UnknownVersion,
        Error::NotForMe,
        Error::Refused,
        Error::WeakKey,
        Error::NotAuthentic,
        Error::NoRandomness,
    ] {
        let m = e.to_string();
        assert!(!m.is_empty() && m.len() < 100, "{m}");
        assert!(!m.bytes().any(|b| b.is_ascii_digit() && m.contains("0x")), "{m}");
    }
}
