//! `mint`'s common name is the caller's (ADR-004): the crate names no
//! application, so the name a certificate carries comes in as a parameter.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use ignition_tls::{TlsError, mint};

fn now() -> time::OffsetDateTime {
    time::OffsetDateTime::UNIX_EPOCH + time::Duration::days(20_000)
}

fn der(pem: &str) -> Vec<u8> {
    rustls_pemfile::certs(&mut pem.as_bytes())
        .next()
        .unwrap()
        .unwrap()
        .as_ref()
        .to_vec()
}

fn holds(haystack: &[u8], needle: &str) -> bool {
    haystack
        .windows(needle.len())
        .any(|w| w == needle.as_bytes())
}

#[test]
fn the_certificate_carries_the_common_name_it_was_given() {
    let minted = mint("Example Door 7f3a", &["localhost".into()], now()).unwrap();
    assert!(holds(&der(&minted.certificate_pem), "Example Door 7f3a"));
}

#[test]
fn another_common_name_gives_another_certificate_name() {
    let a = mint("First Service", &["localhost".into()], now()).unwrap();
    let b = mint("Second Service", &["localhost".into()], now()).unwrap();
    assert!(holds(&der(&a.certificate_pem), "First Service"));
    assert!(!holds(&der(&a.certificate_pem), "Second Service"));
    assert!(holds(&der(&b.certificate_pem), "Second Service"));
}

#[test]
fn the_certificate_carries_no_name_but_the_callers() {
    let minted = mint("Callers Own", &["localhost".into()], now()).unwrap();
    let cert = der(&minted.certificate_pem);
    for other in ["Docket", "Ignition"] {
        assert!(
            !holds(&cert, other),
            "{other} in a certificate named Callers Own"
        );
    }
}

#[test]
fn an_empty_common_name_is_refused() {
    for blank in ["", "   ", "\n"] {
        assert!(
            matches!(
                mint(blank, &["localhost".into()], now()),
                Err(TlsError::NoCommonName)
            ),
            "{blank:?}"
        );
    }
}

#[test]
fn a_common_name_with_unicode_is_kept() {
    let minted = mint("Büro-Tür", &["localhost".into()], now()).unwrap();
    assert!(holds(&der(&minted.certificate_pem), "Büro-Tür"));
}

#[test]
fn the_common_name_does_not_change_the_pin_rule() {
    let minted = mint(
        "Pinned Thing",
        &["localhost".into(), "192.0.2.7".into()],
        now(),
    )
    .unwrap();
    assert_eq!(
        ignition_tls::Pin::of_pem(minted.certificate_pem.as_bytes()).unwrap(),
        minted.pin
    );
}

#[test]
fn no_names_is_still_refused_whatever_the_common_name() {
    assert!(matches!(mint("Named", &[], now()), Err(TlsError::NoNames)));
}
