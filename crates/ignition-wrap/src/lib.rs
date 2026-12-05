//! Wrapping a 32-byte key to a post-quantum public key, and opening it again
//! (ADR-004). Mechanism only: the caller chooses every label, and the crate
//! names no application. It does no I/O but drawing from the system's random
//! number generator, and a failed draw is an error, never a panic. Written
//! test first; see `tests/`.
//!
//! **The suite:** HPKE base mode (RFC 9180) with X-Wing as its KEM, refusing
//! an all-zero X25519 result (`0x647a`, `draft-connolly-cfrg-xwing-kem-11`),
//! HKDF-SHA256 (`0x0001`) and AES-256-GCM (`0x0002`).
//!
//! - [`Seed`]: a private key is its 32-byte seed, never an expanded key.
//! - [`PublicKey`]: 1,216 bytes, refused if its ML-KEM half is out of range or
//!   its X25519 half low-order (the refusing KEM checks only on opening, so a
//!   sender must check before wrapping).
//! - [`KeyId`]: `x1.` and the base64url SHA-256 of the public key.
//! - [`wrap`] and [`unwrap`]: 1,210 bytes, `DKW2` ‖ suite ‖ recipient's id ‖
//!   encapsulation ‖ sealed key and tag.
//! - [`self_lock`] and [`self_open`]: a key a holder locks for itself, under
//!   a key derived from its own seed: 64 bytes, `DKS2` ‖ nonce ‖ sealed key and
//!   tag. Only the seed's holder can have made it.
//! - [`Error`]: every refusal, named; none carries a key or a byte.

use aes_gcm::aead::{Aead as _, KeyInit as _, Payload};
use base64::Engine as _;
use hpke::rand_core::{TryCryptoRng, TryRng};
use hpke::{Deserializable as _, Kem as _, Serializable as _};
use sha2::Digest as _;
use std::convert::Infallible;
use zeroize::{Zeroize as _, Zeroizing};

type XWing = hpke::kem::XWingRejectNonContrib;
type Kdf = hpke::kdf::HkdfSha256;
type Aead = hpke::aead::AesGcm256;

/// Everything refused. No variant carries a key, a seed or a decrypted byte.
#[derive(Debug, Clone, Copy, PartialEq, Eq, thiserror::Error)]
pub enum Error {
    /// Not a wrap, lock, key or id of this kind: wrong length, bad base64url.
    #[error("not a wrap: wrong length or bad base64url")]
    Malformed,
    /// A magic or suite this build doesn't know.
    #[error("a wrap or lock of a version or suite this build doesn't know")]
    UnknownVersion,
    /// The header names another key; read before any decapsulation.
    #[error("wrapped to another key")]
    NotForMe,
    /// X-Wing refused the encapsulation: its X25519 share gave an all-zero result.
    #[error("the wrap's encapsulation was refused (all-zero X25519 result)")]
    Refused,
    /// A public key whose X25519 half is low-order, refused before any wrap.
    #[error("a public key whose X25519 half is low-order")]
    WeakKey,
    /// The seal didn't open: the wrong info, aad or label, or altered.
    #[error("it doesn't open here (wrong label, or altered)")]
    NotAuthentic,
    /// The system's random number generator failed.
    #[error("the system's random number generator failed")]
    NoRandomness,
}

/// A wrap's length in bytes.
pub const WRAP_LEN: usize = 1210;
/// A self-lock's length in bytes.
pub const SELF_LOCK_LEN: usize = 64;
/// A public key's length in bytes: ML-KEM-768's 1,184, then X25519's 32.
pub const PUBLIC_KEY_LEN: usize = 1216;

const WRAP_MAGIC: &[u8; 4] = b"DKW2";
const SELF_MAGIC: &[u8; 4] = b"DKS2";
const SUITE: [u8; 6] = [0x64, 0x7a, 0x00, 0x01, 0x00, 0x02];
const ENC_LEN: usize = 1120;
const RECIPIENT_AT: usize = 10;
const ENC_AT: usize = RECIPIENT_AT + 32;
const SEALED_AT: usize = ENC_AT + ENC_LEN;
const X25519_AT: usize = 1184;

/// A private key: its 32-byte seed. Zeroed when dropped.
pub struct Seed(Zeroizing<[u8; 32]>);

impl Seed {
    /// A new seed from the system's random number generator.
    pub fn generate() -> Result<Seed, Error> {
        let mut b = Zeroizing::new([0u8; 32]);
        getrandom::fill(b.as_mut()).map_err(|_| Error::NoRandomness)?;
        Ok(Seed(b))
    }

    /// A seed kept earlier.
    pub fn from_bytes(bytes: [u8; 32]) -> Seed {
        Seed(Zeroizing::new(bytes))
    }

    /// The seed's bytes, for the caller to keep under its own lock.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }

    /// The public key this seed makes.
    pub fn public_key(&self) -> PublicKey {
        let mut out = Box::new([0u8; PUBLIC_KEY_LEN]);
        out.copy_from_slice(&XWing::sk_to_pk(&self.private()).to_bytes());
        PublicKey(out)
    }

    fn private(&self) -> <XWing as hpke::Kem>::PrivateKey {
        // A 32-byte seed always reads: the KEM's private key is the seed.
        match <XWing as hpke::Kem>::PrivateKey::from_bytes(self.0.as_ref()) {
            Ok(sk) => sk,
            Err(_) => unreachable_seed(),
        }
    }
}

#[cold]
fn unreachable_seed() -> ! {
    // hpke reads any 32 bytes as an X-Wing seed; only a length mismatch can
    // fail, and the type rules that out.
    std::process::abort()
}

/// A public key, checked: 1,216 bytes, its ML-KEM half in range and its
/// X25519 half not low-order.
#[derive(Clone, PartialEq, Eq)]
pub struct PublicKey(Box<[u8; PUBLIC_KEY_LEN]>);

impl std::fmt::Debug for PublicKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "PublicKey({})", self.id())
    }
}

impl PublicKey {
    /// Reads and checks a public key.
    pub fn from_bytes(bytes: &[u8]) -> Result<PublicKey, Error> {
        let arr: [u8; PUBLIC_KEY_LEN] = bytes.try_into().map_err(|_| Error::Malformed)?;
        let mut x = [0u8; 32];
        x.copy_from_slice(&arr[X25519_AT..]);
        if is_low_order(x) {
            return Err(Error::WeakKey);
        }
        <XWing as hpke::Kem>::PublicKey::from_bytes(&arr).map_err(|_| Error::Malformed)?;
        Ok(PublicKey(Box::new(arr)))
    }

    /// The key's bytes.
    pub fn as_bytes(&self) -> &[u8; PUBLIC_KEY_LEN] {
        &self.0
    }

    /// The key's id: the SHA-256 of its bytes.
    pub fn id(&self) -> KeyId {
        KeyId(sha2::Sha256::digest(self.0.as_ref()).into())
    }

    fn hpke(&self) -> Result<<XWing as hpke::Kem>::PublicKey, Error> {
        <XWing as hpke::Kem>::PublicKey::from_bytes(self.0.as_ref()).map_err(|_| Error::Malformed)
    }
}

/// True for a low-order X25519 u-coordinate, in any encoding. A clamped
/// scalar is a multiple of the cofactor 8, so it sends exactly the points of
/// order dividing 8 (on the curve or its twist) to zero.
fn is_low_order(u: [u8; 32]) -> bool {
    x25519_dalek::x25519([0x5c; 32], u) == [0u8; 32]
}

/// A public key's id: `x1.` and the base64url (no padding) of its SHA-256.
#[derive(Clone, Copy, PartialEq, Eq, Hash, Debug)]
pub struct KeyId([u8; 32]);

impl KeyId {
    /// The id's 32 bytes, as a wrap's header carries them.
    pub fn as_bytes(&self) -> &[u8; 32] {
        &self.0
    }
}

impl std::fmt::Display for KeyId {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "x1.{}", to_text(&self.0))
    }
}

impl std::str::FromStr for KeyId {
    type Err = Error;
    fn from_str(s: &str) -> Result<KeyId, Error> {
        let rest = s.strip_prefix("x1.").ok_or(Error::Malformed)?;
        if rest.len() != 43 {
            return Err(Error::Malformed);
        }
        let b = from_text(rest)?;
        Ok(KeyId(b.try_into().map_err(|_| Error::Malformed)?))
    }
}

/// Wraps `key` to `to`, with fresh randomness from the system.
pub fn wrap(to: &PublicKey, info: &[u8], aad: &[u8], key: &[u8; 32]) -> Result<Vec<u8>, Error> {
    let mut r = Zeroizing::new([0u8; 64]);
    getrandom::fill(r.as_mut()).map_err(|_| Error::NoRandomness)?;
    wrap_with_randomness(to, info, aad, key, &r)
}

/// Wraps `key` to `to` with the encapsulation's 64 bytes of randomness given:
/// the draft's `EncapsulateDerand`. For fixed test vectors; anything else
/// calls [`wrap`]. Reusing randomness for two wraps to one key reveals both.
pub fn wrap_with_randomness(
    to: &PublicKey,
    info: &[u8],
    aad: &[u8],
    key: &[u8; 32],
    randomness: &[u8; 64],
) -> Result<Vec<u8>, Error> {
    let mut rng = Given::new(randomness);
    let (enc, sealed) = hpke::single_shot_seal_with_rng::<Aead, Kdf, XWing>(
        &hpke::OpModeS::Base,
        &to.hpke()?,
        info,
        key,
        aad,
        &mut rng,
    )
    .map_err(|_| Error::NotAuthentic)?;
    if !rng.used_exactly() {
        // hpke's X-Wing draws its 64 bytes once; anything else is a changed
        // dependency, and a wrap made from zeros must never leave.
        return Err(Error::NoRandomness);
    }
    let mut out = Vec::with_capacity(WRAP_LEN);
    out.extend_from_slice(WRAP_MAGIC);
    out.extend_from_slice(&SUITE);
    out.extend_from_slice(to.id().as_bytes());
    out.extend_from_slice(&enc.to_bytes());
    out.extend_from_slice(&sealed);
    if out.len() != WRAP_LEN {
        return Err(Error::Malformed);
    }
    Ok(out)
}

/// The key a wrap names as its recipient, read from its header alone.
pub fn recipient(wrapped: &[u8]) -> Result<KeyId, Error> {
    check_header(wrapped)?;
    let mut id = [0u8; 32];
    id.copy_from_slice(&wrapped[RECIPIENT_AT..ENC_AT]);
    Ok(KeyId(id))
}

fn check_header(w: &[u8]) -> Result<(), Error> {
    if w.len() < 4 {
        return Err(Error::Malformed);
    }
    if &w[..4] != WRAP_MAGIC {
        return Err(Error::UnknownVersion);
    }
    if w.len() < 10 {
        return Err(Error::Malformed);
    }
    if w[4..10] != SUITE {
        return Err(Error::UnknownVersion);
    }
    if w.len() != WRAP_LEN {
        return Err(Error::Malformed);
    }
    Ok(())
}

/// Opens a wrap made to `seed`'s public key with these `info` and `aad`.
pub fn unwrap(
    seed: &Seed,
    info: &[u8],
    aad: &[u8],
    wrapped: &[u8],
) -> Result<Zeroizing<[u8; 32]>, Error> {
    if recipient(wrapped)? != seed.public_key().id() {
        return Err(Error::NotForMe);
    }
    let enc = <XWing as hpke::Kem>::EncappedKey::from_bytes(&wrapped[ENC_AT..SEALED_AT])
        .map_err(|_| Error::Malformed)?;
    let opened = hpke::single_shot_open::<Aead, Kdf, XWing>(
        &hpke::OpModeR::Base,
        &seed.private(),
        &enc,
        info,
        &wrapped[SEALED_AT..],
        aad,
    )
    .map_err(|e| match e {
        hpke::HpkeError::DecapError => Error::Refused,
        _ => Error::NotAuthentic,
    })?;
    let mut opened = Zeroizing::new(opened);
    let key: [u8; 32] = opened.as_slice().try_into().map_err(|_| Error::NotAuthentic)?;
    opened.zeroize();
    Ok(Zeroizing::new(key))
}

/// Locks `key` for the seed's own holder, with a fresh nonce.
pub fn self_lock(
    seed: &Seed,
    salt: &[u8],
    info: &[u8],
    aad: &[u8],
    key: &[u8; 32],
) -> Result<Vec<u8>, Error> {
    let mut nonce = [0u8; 12];
    getrandom::fill(&mut nonce).map_err(|_| Error::NoRandomness)?;
    self_lock_with_nonce(seed, salt, info, aad, key, &nonce)
}

/// Locks `key` with the nonce given. For fixed test vectors; anything else
/// calls [`self_lock`]. A nonce reused under one seed and salt breaks the lock.
pub fn self_lock_with_nonce(
    seed: &Seed,
    salt: &[u8],
    info: &[u8],
    aad: &[u8],
    key: &[u8; 32],
    nonce: &[u8; 12],
) -> Result<Vec<u8>, Error> {
    let cipher = self_cipher(seed, salt, info)?;
    let sealed = cipher
        .encrypt(aes_gcm::Nonce::from_slice(nonce), Payload { msg: key, aad })
        .map_err(|_| Error::NotAuthentic)?;
    let mut out = Vec::with_capacity(SELF_LOCK_LEN);
    out.extend_from_slice(SELF_MAGIC);
    out.extend_from_slice(nonce);
    out.extend_from_slice(&sealed);
    Ok(out)
}

/// Opens a self-lock.
pub fn self_open(
    seed: &Seed,
    salt: &[u8],
    info: &[u8],
    aad: &[u8],
    locked: &[u8],
) -> Result<Zeroizing<[u8; 32]>, Error> {
    if locked.len() < 4 {
        return Err(Error::Malformed);
    }
    if &locked[..4] != SELF_MAGIC {
        return Err(Error::UnknownVersion);
    }
    if locked.len() != SELF_LOCK_LEN {
        return Err(Error::Malformed);
    }
    let cipher = self_cipher(seed, salt, info)?;
    let opened = cipher
        .decrypt(aes_gcm::Nonce::from_slice(&locked[4..16]), Payload { msg: &locked[16..], aad })
        .map_err(|_| Error::NotAuthentic)?;
    let mut opened = Zeroizing::new(opened);
    let key: [u8; 32] = opened.as_slice().try_into().map_err(|_| Error::NotAuthentic)?;
    opened.zeroize();
    Ok(Zeroizing::new(key))
}

fn self_cipher(seed: &Seed, salt: &[u8], info: &[u8]) -> Result<aes_gcm::Aes256Gcm, Error> {
    let mut k = Zeroizing::new([0u8; 32]);
    hkdf::Hkdf::<sha2::Sha256>::new(Some(salt), seed.as_bytes())
        .expand(info, k.as_mut())
        .map_err(|_| Error::Malformed)?;
    aes_gcm::Aes256Gcm::new_from_slice(k.as_ref()).map_err(|_| Error::Malformed)
}

/// Bytes as base64url without padding, as wraps and keys travel.
pub fn to_text(bytes: &[u8]) -> String {
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}

/// Base64url without padding back to bytes; anything else is refused.
pub fn from_text(text: &str) -> Result<Vec<u8>, Error> {
    base64::engine::general_purpose::URL_SAFE_NO_PAD
        .decode(text)
        .map_err(|_| Error::Malformed)
}

/// Serves exactly the randomness it was given, once; asked for more, it
/// serves zeros and remembers, so the wrap is refused rather than sent.
struct Given {
    bytes: Zeroizing<[u8; 64]>,
    used: usize,
    overdrawn: bool,
}

impl Given {
    fn new(r: &[u8; 64]) -> Given {
        Given { bytes: Zeroizing::new(*r), used: 0, overdrawn: false }
    }
    fn used_exactly(&self) -> bool {
        self.used == 64 && !self.overdrawn
    }
}

impl TryRng for Given {
    type Error = Infallible;
    fn try_next_u32(&mut self) -> Result<u32, Infallible> {
        let mut b = [0; 4];
        self.try_fill_bytes(&mut b)?;
        Ok(u32::from_le_bytes(b))
    }
    fn try_next_u64(&mut self) -> Result<u64, Infallible> {
        let mut b = [0; 8];
        self.try_fill_bytes(&mut b)?;
        Ok(u64::from_le_bytes(b))
    }
    fn try_fill_bytes(&mut self, dst: &mut [u8]) -> Result<(), Infallible> {
        let left = 64 - self.used;
        if dst.len() > left {
            self.overdrawn = true;
            dst.fill(0);
            return Ok(());
        }
        dst.copy_from_slice(&self.bytes[self.used..self.used + dst.len()]);
        self.used += dst.len();
        Ok(())
    }
}

impl TryCryptoRng for Given {}
