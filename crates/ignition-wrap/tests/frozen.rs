//! `vectors-v2.json`: made once from fixed inputs, then frozen. Every build
//! must make exactly these bytes and give exactly these refusals; a change is
//! a new version beside it, never an edit. A WebAssembly build and a second
//! implementation are held to the same file.
//!
//! Made with `cargo test -p ignition-wrap --test frozen -- --ignored`, which
//! writes the file only when it is missing.

#![allow(clippy::unwrap_used, clippy::expect_used, clippy::panic)]

mod common;

use common::*;
use ignition_wrap::{self as wrap, Error, PublicKey, Seed};
use serde::{Deserialize, Serialize};

const FILE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/vectors-v2.json");

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Vectors {
    about: String,
    keys: Vec<Key>,
    wraps: Vec<Wrap>,
    self_locks: Vec<SelfLock>,
    refusals: Vec<Refusal>,
    weak_keys: Vec<WeakKey>,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Key {
    seed: String,
    public_key: String,
    key_id: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Wrap {
    name: String,
    recipient: usize,
    info: String,
    aad: String,
    randomness: String,
    key: String,
    wrap: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct SelfLock {
    seed: usize,
    salt: String,
    info: String,
    aad: String,
    nonce: String,
    key: String,
    lock: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct Refusal {
    name: String,
    opener: usize,
    info: String,
    aad: String,
    wrap: String,
    error: String,
}

#[derive(Serialize, Deserialize, PartialEq, Debug)]
struct WeakKey {
    name: String,
    public_key: String,
    error: String,
}

fn seeds() -> Vec<Seed> {
    (0..3).map(|n| Seed::from_bytes(bytes32(&format!("ignition-wrap/v2/seed/{n}")))).collect()
}

fn make() -> Vectors {
    let seeds = seeds();
    let keys = seeds
        .iter()
        .map(|s| Key {
            seed: hex::encode(s.as_bytes()),
            public_key: hex::encode(s.public_key().as_bytes()),
            key_id: s.public_key().id().to_string(),
        })
        .collect();

    let purposes: [(&str, usize, &str, &str); 3] = [
        ("join", 0, "example/v2/join", "example/v2/join\nvault-key=k-1\nrecipient=R\ncomputer=c-1"),
        ("recovery", 1, "example/v2/recovery", "example/v2/recovery\nvault-key=k-1\nrecipient=R"),
        ("unlock", 2, "example/v2/unlock", "example/v2/unlock\nsecret=s-1\nrecipient=R\ncomputer=c-1"),
    ];
    let mut wraps = Vec::new();
    for (name, r, info, aad) in purposes {
        let pk = seeds[r].public_key();
        let aad = aad.replace('R', &pk.id().to_string());
        let randomness = bytes64(&format!("ignition-wrap/v2/randomness/{name}"));
        let key = bytes32(&format!("ignition-wrap/v2/key/{name}"));
        let w = wrap::wrap_with_randomness(&pk, info.as_bytes(), aad.as_bytes(), &key, &randomness)
            .expect("wraps");
        wraps.push(Wrap {
            name: name.to_owned(),
            recipient: r,
            info: info.to_owned(),
            aad,
            randomness: hex::encode(randomness),
            key: hex::encode(key),
            wrap: hex::encode(w),
        });
    }

    let nonce = [0x5a; 12];
    let key = bytes32("ignition-wrap/v2/key/self");
    let (salt, info, aad) = ("example/v2/self", "example/v2/self-lock", "example/v2/self/s-1/c-1");
    let lock = wrap::self_lock_with_nonce(&seeds[0], salt.as_bytes(), info.as_bytes(), aad.as_bytes(), &key, &nonce)
        .expect("locks");
    let self_locks = vec![SelfLock {
        seed: 0,
        salt: salt.to_owned(),
        info: info.to_owned(),
        aad: aad.to_owned(),
        nonce: hex::encode(nonce),
        key: hex::encode(key),
        lock: hex::encode(lock),
    }];

    let join = &wraps[0];
    let good = hex::decode(&join.wrap).expect("hex");
    let mut refusals = Vec::new();
    let mut refuse = |name: &str, opener: usize, aad: &str, w: Vec<u8>, error: Error| {
        refusals.push(Refusal {
            name: name.to_owned(),
            opener,
            info: join.info.clone(),
            aad: aad.to_owned(),
            wrap: hex::encode(w),
            error: format!("{error:?}"),
        });
    };
    refuse("another key", 1, &join.aad, good.clone(), Error::NotForMe);
    refuse("another aad", 0, &join.aad.replace("c-1", "c-2"), good.clone(), Error::NotAuthentic);
    for (part, at, error) in [
        ("magic", 0, Error::UnknownVersion),
        ("suite", 9, Error::UnknownVersion),
        ("recipient", 10, Error::NotForMe),
        ("enc", 42, Error::NotAuthentic),
        ("sealed key", 1162, Error::NotAuthentic),
        ("tag", 1209, Error::NotAuthentic),
    ] {
        let mut w = good.clone();
        w[at] ^= 0x01;
        refuse(&format!("a flipped byte in the {part}"), 0, &join.aad, w, error);
    }
    for n in [0, 3, 9, 41, 1161, 1209] {
        refuse(&format!("cut to {n} bytes"), 0, &join.aad, good[..n].to_vec(), Error::Malformed);
    }
    let mut v3 = good.clone();
    v3[..4].copy_from_slice(b"DKW3");
    refuse("an unknown magic", 0, &join.aad, v3, Error::UnknownVersion);
    let mut chacha = good.clone();
    chacha[8..10].copy_from_slice(&[0, 3]);
    refuse("an unknown suite", 0, &join.aad, chacha, Error::UnknownVersion);
    for (i, point) in low_order_points().iter().enumerate() {
        let mut w = good.clone();
        w[ENC_X25519].copy_from_slice(point);
        refuse(&format!("a low-order share, point {i}"), 0, &join.aad, w, Error::Refused);
    }

    let pk = seeds[0].public_key();
    let weak_keys = low_order_points()
        .iter()
        .enumerate()
        .map(|(i, point)| {
            let mut b = pk.as_bytes().to_vec();
            b[PK_X25519].copy_from_slice(point);
            WeakKey {
                name: format!("an X25519 half at low-order point {i}"),
                public_key: hex::encode(b),
                error: format!("{:?}", Error::WeakKey),
            }
        })
        .collect();

    Vectors {
        about: "ignition-wrap v2: X-Wing (0x647a, refusing) through HPKE base mode, HKDF-SHA256 (0x0001), AES-256-GCM (0x0002). Hex throughout. Frozen: a change is a new version, never an edit.".to_owned(),
        keys,
        wraps,
        self_locks,
        refusals,
        weak_keys,
    }
}

fn frozen() -> Vectors {
    let text = std::fs::read_to_string(FILE).expect("tests/vectors-v2.json: make it once with --ignored");
    serde_json::from_str(&text).expect("the frozen vectors")
}

#[test]
#[ignore = "writes tests/vectors-v2.json once; never overwrites"]
fn make_the_frozen_vectors_once() {
    assert!(!std::path::Path::new(FILE).exists(), "frozen: a change is a new version, never an edit");
    let text = serde_json::to_string_pretty(&make()).expect("json");
    std::fs::write(FILE, text + "\n").expect("writes");
}

#[test]
fn this_build_makes_exactly_the_frozen_vectors() {
    assert_eq!(make(), frozen());
}

#[test]
fn every_frozen_wrap_and_lock_opens_from_the_file_alone() {
    let v = frozen();
    let seeds: Vec<Seed> = v.keys.iter().map(|k| Seed::from_bytes(hex32(&k.seed))).collect();
    for (k, s) in v.keys.iter().zip(&seeds) {
        let pk = PublicKey::from_bytes(&hex::decode(&k.public_key).expect("hex")).expect("pk");
        assert_eq!(pk, s.public_key());
        assert_eq!(pk.id().to_string(), k.key_id);
    }
    for w in &v.wraps {
        let got = wrap::unwrap(&seeds[w.recipient], w.info.as_bytes(), w.aad.as_bytes(), &hex::decode(&w.wrap).expect("hex"))
            .expect(&w.name);
        assert_eq!(hex::encode(*got), w.key, "{}", w.name);
    }
    for l in &v.self_locks {
        let got = wrap::self_open(&seeds[l.seed], l.salt.as_bytes(), l.info.as_bytes(), l.aad.as_bytes(), &hex::decode(&l.lock).expect("hex"))
            .expect("opens");
        assert_eq!(hex::encode(*got), l.key);
    }
}

#[test]
fn every_frozen_refusal_gives_its_error() {
    let v = frozen();
    let seeds: Vec<Seed> = v.keys.iter().map(|k| Seed::from_bytes(hex32(&k.seed))).collect();
    for r in &v.refusals {
        let got = wrap::unwrap(&seeds[r.opener], r.info.as_bytes(), r.aad.as_bytes(), &hex::decode(&r.wrap).expect("hex"));
        assert_eq!(got.err().map(|e| format!("{e:?}")), Some(r.error.clone()), "{}", r.name);
    }
    for k in &v.weak_keys {
        let got = PublicKey::from_bytes(&hex::decode(&k.public_key).expect("hex"));
        assert_eq!(got.err().map(|e| format!("{e:?}")), Some(k.error.clone()), "{}", k.name);
    }
}
