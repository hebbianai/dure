//! Bytes as lowercase hexadecimal: the one spelling of a key, a signature or a
//! hash in this crate.

use super::Malformed;

/// Bytes of a fixed length that are written as lowercase hexadecimal, so a
/// value has exactly one spelling.
///
/// With `@text` it makes the type and its spelling, and the type says in its
/// own `from_bytes` which bytes it takes. Without, it takes any.
macro_rules! hex_bytes {
    ($(#[$doc:meta])* $name:ident, $bytes:literal) => {
        $crate::identity::hex_bytes!(@text $(#[$doc])* $name, $bytes);

        impl $name {
            pub const fn new(bytes: [u8; $bytes]) -> Self {
                Self(bytes)
            }

            fn from_bytes(bytes: [u8; $bytes]) -> Result<Self, $crate::identity::Malformed> {
                Ok(Self(bytes))
            }
        }
    };
    (@text $(#[$doc:meta])* $name:ident, $bytes:literal) => {
        $(#[$doc])*
        #[derive(
            Clone, Copy, Eq, Hash, Ord, PartialEq, PartialOrd, serde::Deserialize, serde::Serialize,
        )]
        #[serde(try_from = "String", into = "String")]
        pub struct $name([u8; $bytes]);

        impl $name {
            pub const fn as_bytes(&self) -> &[u8; $bytes] {
                &self.0
            }

            pub fn parse(text: &str) -> Result<Self, $crate::identity::Malformed> {
                $crate::identity::hex::from_hex(text).and_then(Self::from_bytes)
            }
        }

        impl TryFrom<String> for $name {
            type Error = $crate::identity::Malformed;

            fn try_from(text: String) -> Result<Self, Self::Error> {
                Self::parse(&text)
            }
        }

        impl From<$name> for String {
            fn from(value: $name) -> Self {
                value.to_string()
            }
        }

        impl std::fmt::Display for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                self.0
                    .iter()
                    .try_for_each(|byte| write!(formatter, "{byte:02x}"))
            }
        }

        impl std::fmt::Debug for $name {
            fn fmt(&self, formatter: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
                write!(formatter, "{}({self})", stringify!($name))
            }
        }
    };
}
pub(crate) use hex_bytes;

pub(crate) fn from_hex<const N: usize>(text: &str) -> Result<[u8; N], Malformed> {
    let digits = text.as_bytes();
    if digits.len() != N * 2 {
        return Err(Malformed::Length);
    }
    let value = |digit: u8| match digit {
        b'0'..=b'9' => Ok(digit - b'0'),
        b'a'..=b'f' => Ok(digit - b'a' + 10),
        _ => Err(Malformed::NotHex),
    };
    let mut bytes = [0; N];
    for (byte, pair) in bytes.iter_mut().zip(digits.chunks_exact(2)) {
        *byte = value(pair[0])? << 4 | value(pair[1])?;
    }
    Ok(bytes)
}
