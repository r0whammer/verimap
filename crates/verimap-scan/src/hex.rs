//! Fixed-length values written as lowercase hexadecimal digits.

use std::fmt;

use serde::{Deserialize, Deserializer, Serialize, Serializer, de::Error};

/// `N` bytes, written as exactly `2 * N` lowercase hexadecimal digits.
#[derive(Clone, Copy, PartialEq, Eq, PartialOrd, Ord, Hash)]
pub struct Hex<const N: usize>([u8; N]);

/// The SHA-256 of a file.
pub type FileHash = Hex<32>;

/// The random number that identifies a room. It says nothing about the room.
pub type RoomId = Hex<16>;

impl<const N: usize> Hex<N> {
    /// Wraps bytes.
    pub fn from_bytes(bytes: [u8; N]) -> Self {
        Self(bytes)
    }

    /// Reads exactly `2 * N` lowercase hexadecimal digits.
    pub fn parse(text: &str) -> Option<Self> {
        let digit = |byte: u8| match byte {
            b'0'..=b'9' => Some(byte - b'0'),
            b'a'..=b'f' => Some(byte - b'a' + 10),
            _ => None,
        };
        let (pairs, rest) = text.as_bytes().as_chunks::<2>();
        if pairs.len() != N || !rest.is_empty() {
            return None;
        }
        let mut bytes = [0; N];
        for (byte, [high, low]) in bytes.iter_mut().zip(pairs) {
            *byte = digit(*high)? << 4 | digit(*low)?;
        }
        Some(Self(bytes))
    }
}

impl<const N: usize> fmt::Display for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        self.0.iter().try_for_each(|byte| write!(f, "{byte:02x}"))
    }
}

impl<const N: usize> fmt::Debug for Hex<N> {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        fmt::Display::fmt(self, f)
    }
}

impl<const N: usize> Serialize for Hex<N> {
    fn serialize<S: Serializer>(&self, serializer: S) -> Result<S::Ok, S::Error> {
        serializer.collect_str(self)
    }
}

impl<'de, const N: usize> Deserialize<'de> for Hex<N> {
    fn deserialize<D: Deserializer<'de>>(deserializer: D) -> Result<Self, D::Error> {
        let text = String::deserialize(deserializer)?;
        Self::parse(&text).ok_or_else(|| {
            D::Error::custom(format_args!("expected {} lowercase hex digits", N * 2))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_one_spelling_is_read() {
        let hex = Hex::from_bytes([0x00, 0x9a, 0xff]);
        assert_eq!(format!("{hex} {hex:?}"), "009aff 009aff");
        assert_eq!(Hex::parse("009aff"), Some(hex));
        for wrong in [
            "009AFF", "009af", "009aff0", "009aff00", "+09aff", "00 aff", "00é0f", "",
        ] {
            assert_eq!(Hex::<3>::parse(wrong), None, "{wrong}");
        }
    }

    #[test]
    fn json_uses_the_same_spelling() {
        let hex = Hex::from_bytes([1, 2]);
        assert_eq!(serde_json::to_string(&hex).unwrap(), "\"0102\"");
        assert_eq!(serde_json::from_str::<Hex<2>>("\"0102\"").unwrap(), hex);
        let error = serde_json::from_str::<Hex<2>>("\"01\"").unwrap_err();
        assert!(error.to_string().contains("expected 4 lowercase hex"));
        assert!(serde_json::from_str::<Hex<2>>("7").is_err());
    }
}
