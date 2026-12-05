//! Held to vectors this crate didn't make:
//!
//! - `xwing-draft-vectors.json`: X-Wing's own, from the draft's repository
//!   (github.com/dconnolly/draft-connolly-cfrg-xwing-kem, `spec/test-vectors.json`,
//!   fetched 2026-12-05). Seed to public key, and a fixed encapsulation to its
//!   ciphertext and shared secret.
//! - `hpke-pq-xwing-hkdf-vector.json`: the HPKE-PQ vector for X-Wing with
//!   HKDF-SHA256 (the `hpke` crate's `test-vectors/pq-6433c8f.json`, the one
//!   record with KEM 0x647a and KDF 0x0001, fetched 2026-12-05). Its AEAD is
//!   ChaCha20-Poly1305 where ours is AES-256-GCM: everything before the AEAD
//!   (the KEM and the key schedule) is ours exactly. No published vector has
//!   our whole suite; a second implementation checks that.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use hpke::{Deserializable as _, Kem as _, Serializable as _};
use ignition_wrap::{self as wrap, Seed};
use serde::Deserialize;

type XWing = hpke::kem::XWingRejectNonContrib;

#[derive(Deserialize)]
struct Draft {
    seed: String,
    eseed: String,
    ss: String,
    pk: String,
    ct: String,
}

fn draft() -> Vec<Draft> {
    serde_json::from_str(include_str!("xwing-draft-vectors.json")).expect("the draft's vectors")
}

#[test]
fn the_drafts_seeds_make_its_public_keys_through_this_crate() {
    for (i, v) in draft().iter().enumerate() {
        let pk = Seed::from_bytes(hex32(&v.seed)).public_key();
        assert_eq!(hex::encode(pk.as_bytes()), v.pk, "vector {i}");
    }
}

#[test]
fn the_drafts_encapsulations_match_through_hpke() {
    for (i, v) in draft().iter().enumerate() {
        let sk = <XWing as hpke::Kem>::PrivateKey::from_bytes(&hex::decode(&v.seed).expect("hex"))
            .expect("seed");
        let pk = XWing::sk_to_pk(&sk);
        assert_eq!(hex::encode(pk.to_bytes()), v.pk, "vector {i}");
        let mut rng = Fixed(hex::decode(&v.eseed).expect("hex"));
        let (ss, enc) = XWing::encap_with_rng(&pk, None, &mut rng).expect("encapsulates");
        assert_eq!(hex::encode(enc.to_bytes()), v.ct, "vector {i}: ciphertext");
        assert_eq!(hex::encode(ss.0), v.ss, "vector {i}: shared secret");
        let back = XWing::decap(
            &sk,
            None,
            &<XWing as hpke::Kem>::EncappedKey::from_bytes(&enc.to_bytes()).expect("enc"),
        )
        .expect("decapsulates");
        assert_eq!(hex::encode(back.0), v.ss, "vector {i}: decapsulated");
    }
}

#[test]
fn a_wrap_with_the_drafts_randomness_carries_the_drafts_ciphertext() {
    for (i, v) in draft().iter().enumerate() {
        let s = Seed::from_bytes(hex32(&v.seed));
        let r: [u8; 64] = hex::decode(&v.eseed).expect("hex").try_into().expect("64");
        let w = wrap::wrap_with_randomness(&s.public_key(), b"i", b"a", &[7; 32], &r)
            .expect("wraps");
        assert_eq!(hex::encode(&w[ENC]), v.ct, "vector {i}");
        assert_eq!(*wrap::unwrap(&s, b"i", b"a", &w).expect("opens"), [7; 32]);
    }
}

#[derive(Deserialize)]
struct Pq {
    mode: u8,
    kem_id: u16,
    kdf_id: u16,
    aead_id: u16,
    info: String,
    #[serde(rename = "ikmE")]
    ikm_e: String,
    #[serde(rename = "skRm")]
    sk_rm: String,
    #[serde(rename = "pkRm")]
    pk_rm: String,
    enc: String,
    encryptions: Vec<Encryption>,
}

#[derive(Deserialize)]
struct Encryption {
    aad: String,
    pt: String,
    ct: String,
}

#[test]
fn the_hpke_pq_vector_matches_the_kem_and_key_schedule() {
    let v: Pq = serde_json::from_str(include_str!("hpke-pq-xwing-hkdf-vector.json")).expect("vector");
    assert_eq!((v.mode, v.kem_id, v.kdf_id, v.aead_id), (0, 0x647a, 0x0001, 0x0003));
    // Its private key is an X-Wing seed, as ours are.
    let s = Seed::from_bytes(hex32(&v.sk_rm));
    assert_eq!(hex::encode(s.public_key().as_bytes()), v.pk_rm);
    let pk = <XWing as hpke::Kem>::PublicKey::from_bytes(s.public_key().as_bytes()).expect("pk");
    let first = &v.encryptions[0];
    let (enc, ct) = hpke::single_shot_seal_with_rng::<
        hpke::aead::ChaCha20Poly1305,
        hpke::kdf::HkdfSha256,
        XWing,
    >(
        &hpke::OpModeS::Base,
        &pk,
        &hex::decode(&v.info).expect("hex"),
        &hex::decode(&first.pt).expect("hex"),
        &hex::decode(&first.aad).expect("hex"),
        &mut Fixed(hex::decode(&v.ikm_e).expect("hex")),
    )
    .expect("seals");
    assert_eq!(hex::encode(enc.to_bytes()), v.enc);
    assert_eq!(hex::encode(ct), first.ct);
}
