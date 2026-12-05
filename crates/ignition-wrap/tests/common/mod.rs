//! Helpers shared by the tests.
#![allow(dead_code, clippy::unwrap_used, clippy::expect_used, clippy::panic)]

use hpke::rand_core::{TryCryptoRng, TryRng};
use sha2::Digest as _;
use std::convert::Infallible;

/// Serves exactly the bytes it was given: an encapsulation's fixed
/// randomness, as the vectors give it. Asked for more, it fails the test.
pub struct Fixed(pub Vec<u8>);

impl TryRng for Fixed {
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
        assert!(dst.len() <= self.0.len(), "asked for more randomness than the vector gives");
        dst.copy_from_slice(&self.0[..dst.len()]);
        self.0.drain(..dst.len());
        Ok(())
    }
}
impl TryCryptoRng for Fixed {}

/// A fixed 32 bytes from a name, so every input of a test is reproducible.
pub fn bytes32(name: &str) -> [u8; 32] {
    sha2::Sha256::digest(name.as_bytes()).into()
}

/// A fixed 64 bytes from a name: an encapsulation's randomness.
pub fn bytes64(name: &str) -> [u8; 64] {
    let mut out = [0; 64];
    out[..32].copy_from_slice(&bytes32(&format!("{name}/0")));
    out[32..].copy_from_slice(&bytes32(&format!("{name}/1")));
    out
}

pub fn hex32(s: &str) -> [u8; 32] {
    hex::decode(s).expect("hex").try_into().expect("32 bytes")
}

/// The draft's list of low-order X25519 points, from curve25519-dalek.
pub fn low_order_points() -> Vec<[u8; 32]> {
    curve25519_dalek::constants::X25519_LOW_ORDER_POINTS
        .iter()
        .map(|p| p.0)
        .collect()
}

/// Where a wrap's parts sit (the protocol's §4.1).
pub const MAGIC: std::ops::Range<usize> = 0..4;
pub const SUITE: std::ops::Range<usize> = 4..10;
pub const RECIPIENT: std::ops::Range<usize> = 10..42;
pub const ENC: std::ops::Range<usize> = 42..1162;
/// The X25519 half of the encapsulation: the last 32 bytes of `enc`.
pub const ENC_X25519: std::ops::Range<usize> = 1130..1162;
pub const SEALED: std::ops::Range<usize> = 1162..1210;
/// The X25519 half of a public key: its last 32 bytes.
pub const PK_X25519: std::ops::Range<usize> = 1184..1216;
