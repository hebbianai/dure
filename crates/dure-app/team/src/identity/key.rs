//! A public key, and the one check of which keys are taken at all.

use super::Malformed;
use super::hex::hex_bytes;

hex_bytes!(
    @text
    /// The public half of an Ed25519 key: a person's, a device's or an
    /// invite's.
    ///
    /// It never holds a key under which signatures can be made without a
    /// secret. Every way to get one, [`PublicKey::from_bytes`],
    /// [`PublicKey::parse`] and reading a document, refuses those, so
    /// whoever has a `PublicKey` has nothing left to check.
    PublicKey,
    32
);

impl PublicKey {
    /// Takes the 32 bytes of a key, unless it has small order or is not
    /// written in the one canonical way.
    pub fn from_bytes(bytes: [u8; 32]) -> Result<Self, Malformed> {
        if is_weak(bytes) {
            return Err(Malformed::WeakKey);
        }
        Ok(Self(bytes))
    }
}

/// 2^255 - 19, the first number that is too large, as little-endian bytes.
const PRIME: [u8; 32] = [
    0xed, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff,
    0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0xff, 0x7f,
];

/// The curve's points of small order, without the sign: of order four, one
/// and two, and the two pairs of order eight.
const SMALL_ORDER: [[u8; 32]; 5] = [
    [0; 32],
    {
        let mut one = [0; 32];
        one[0] = 1;
        one
    },
    {
        let mut minus_one = PRIME;
        minus_one[0] -= 1;
        minus_one
    },
    [
        0x26, 0xe8, 0x95, 0x8f, 0xc2, 0xb2, 0x27, 0xb0, 0x45, 0xc3, 0xf4, 0x89, 0xf2, 0xef, 0x98,
        0xf0, 0xd5, 0xdf, 0xac, 0x05, 0xd3, 0xc6, 0x33, 0x39, 0xb1, 0x38, 0x02, 0x88, 0x6d, 0x53,
        0xfc, 0x05,
    ],
    [
        0xc7, 0x17, 0x6a, 0x70, 0x3d, 0x4d, 0xd8, 0x4f, 0xba, 0x3c, 0x0b, 0x76, 0x0d, 0x10, 0x67,
        0x0f, 0x2a, 0x20, 0x53, 0xfa, 0x2c, 0x39, 0xcc, 0xc6, 0x4e, 0xc7, 0xfd, 0x77, 0x92, 0xac,
        0x03, 0x7a,
    ],
];

/// The points of small order are a fixed list, so this needs no arithmetic on
/// the curve.
fn is_weak(mut bytes: [u8; 32]) -> bool {
    // The top bit is the sign of the other coordinate.
    bytes[31] &= 0x7f;
    let reduced = bytes.iter().rev().lt(PRIME.iter().rev());
    !reduced || SMALL_ORDER.contains(&bytes)
}
