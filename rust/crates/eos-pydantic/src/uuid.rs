//! The UUID parser of the `uuid` crate 1.23.4, the version in the lock of pydantic-core
//! 2.50.5: `Uuid::parse_str` and `Uuid::from_slice` with the messages of their errors
//! (`src/parser.rs`, `src/error.rs`, `src/builder.rs` of uuid 1.23.4, MIT or Apache-2.0).
//!
//! Ported as is: when the parse fails, the error looks at every character of the input as
//! its low byte (`character as u8`), so a character such as `š` (U+0161) passes as `a` and
//! the error is about the length or the groups instead of the character.

use std::fmt;

/// A UUID: 16 bytes, most significant first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Uuid(pub [u8; 16]);

/// An error of `Uuid::parse_str` or `Uuid::from_slice`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum UuidError {
    /// `ParseChar`.
    Char {
        /// The character.
        character: char,
        /// Its byte index.
        index: usize,
    },
    /// `ParseByteLength`.
    ByteLength(usize),
    /// `ParseGroupCount`.
    GroupCount(usize),
    /// `ParseGroupLength`.
    GroupLength {
        /// The group, from 0.
        group: usize,
        /// Its length.
        len: usize,
    },
    /// `ParseInvalidUTF8`.
    InvalidUtf8,
    /// `ParseLength`.
    Length(usize),
}

impl fmt::Display for UuidError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match *self {
            Self::Char { character, index } => {
                write!(f, "invalid character: found `{character}` at {index}")
            }
            Self::ByteLength(len) => write!(f, "invalid length: expected 16 bytes, found {len}"),
            Self::GroupCount(count) => write!(f, "invalid group count: expected 5, found {count}"),
            Self::GroupLength { group, len } => {
                let expected = [8, 4, 4, 4, 12].get(group).copied().unwrap_or(0);
                write!(
                    f,
                    "invalid group length in group {group}: expected {expected}, found {len}"
                )
            }
            Self::InvalidUtf8 => f.write_str("non-UTF8 input"),
            Self::Length(len) => write!(f, "invalid length: found {len}"),
        }
    }
}

impl std::error::Error for UuidError {}

/// The value of a hex digit, `0xff` for any other byte (`HEX_TABLE`).
fn hex(byte: u8) -> u8 {
    match byte {
        b'0'..=b'9' => byte - b'0',
        b'a'..=b'f' => byte - b'a' + 10,
        b'A'..=b'F' => byte - b'A' + 10,
        _ => 0xff,
    }
}

/// `parse_simple` (speculative) and `parse_hyphenated`: `None` where `InvalidUuid` is returned.
fn decode(digits: &[u8], hyphenated: bool) -> Option<[u8; 16]> {
    let mut bytes = [0; 16];
    if hyphenated {
        if digits.len() != 36 || [digits[8], digits[13], digits[18], digits[23]] != [b'-'; 4] {
            return None;
        }
        for (pair, start) in [0, 4, 9, 14, 19, 24, 28, 32].into_iter().enumerate() {
            let [h1, h2, h3, h4] = [0, 1, 2, 3].map(|offset| hex(digits[start + offset]));
            if h1 | h2 | h3 | h4 == 0xff {
                return None;
            }
            bytes[pair * 2] = (h1 << 4) | h2;
            bytes[pair * 2 + 1] = (h3 << 4) | h4;
        }
    } else {
        if digits.len() != 32 {
            return None;
        }
        for (index, byte) in bytes.iter_mut().enumerate() {
            let (h1, h2) = (hex(digits[index * 2]), hex(digits[index * 2 + 1]));
            if h1 | h2 == 0xff {
                return None;
            }
            *byte = (h1 << 4) | h2;
        }
    }
    Some(bytes)
}

/// `InvalidUuid::into_err` with `RequestedUuid::Any` (`hyphenated` false) or
/// `RequestedUuid::Hyphenated` (`hyphenated` true). `try_parse` hands over the text between
/// the braces or after `urn:uuid:` when a braced or URN form of the right length fails, so
/// the positions of its errors count from there.
fn into_error(input: &str, requested_hyphenated: bool) -> UuidError {
    let bytes = input.as_bytes();
    if bytes.is_empty() || bytes.len() > 45 {
        return UuidError::Length(bytes.len());
    }
    let mut hyphenated = true;
    let bounds = if requested_hyphenated {
        0..bytes.len()
    } else if bytes.len() >= 2 && bytes[0] == b'{' && bytes[bytes.len() - 1] == b'}' {
        1..bytes.len() - 1
    } else if bytes.starts_with(b"urn:uuid:") {
        "urn:uuid:".len()..bytes.len()
    } else {
        hyphenated = false;
        0..bytes.len()
    };
    let mut hyphen_count = 0;
    let mut group_bounds = [0; 4];
    // `bounds` lies on ASCII bytes, so it is a char boundary.
    let digits = input.get(bounds.clone()).unwrap_or("");
    for (index, character) in digits.char_indices() {
        #[allow(
            clippy::cast_possible_truncation,
            reason = "uuid 1.23.4 takes the low byte"
        )]
        let byte = (character as u32 as u8).to_ascii_lowercase();
        match byte {
            b'0'..=b'9' | b'a'..=b'f' => {}
            b'-' => {
                hyphenated = true;
                if hyphen_count < 4 {
                    group_bounds[hyphen_count] = index;
                }
                hyphen_count += 1;
            }
            _ => {
                return UuidError::Char {
                    character,
                    index: index + bounds.start,
                };
            }
        }
    }
    if !hyphenated {
        return UuidError::Length(input.len());
    }
    if hyphen_count != 4 {
        return UuidError::GroupCount(hyphen_count + 1);
    }
    const BLOCK_STARTS: [usize; 5] = [0, 9, 14, 19, 24];
    for group in 0..4 {
        if group_bounds[group] != BLOCK_STARTS[group + 1] - 1 {
            return UuidError::GroupLength {
                group,
                len: group_bounds[group].wrapping_sub(BLOCK_STARTS[group]),
            };
        }
    }
    UuidError::GroupLength {
        group: 4,
        len: input.len().wrapping_sub(BLOCK_STARTS[4]),
    }
}

impl Uuid {
    /// `Uuid::parse_str`: simple, hyphenated, braced or URN form.
    ///
    /// # Errors
    ///
    /// The error of uuid 1.23.4 for any other text.
    pub fn parse_str(input: &str) -> Result<Self, UuidError> {
        let bytes = input.as_bytes();
        // The braces and the prefix are ASCII, so the inner text starts on a char boundary.
        let (digits, hyphenated) = match bytes.len() {
            32 => (input, false),
            36 => (input, true),
            38 if bytes[0] == b'{' && bytes[37] == b'}' => (input.get(1..37).unwrap_or(""), true),
            45 if bytes.starts_with(b"urn:uuid:") => (input.get(9..).unwrap_or(""), true),
            _ => return Err(into_error(input, false)),
        };
        decode(digits.as_bytes(), hyphenated)
            .map(Self)
            .ok_or_else(|| into_error(digits, hyphenated))
    }

    /// `Uuid::from_slice`: 16 bytes.
    ///
    /// # Errors
    ///
    /// `ParseByteLength` for any other length.
    pub fn from_slice(bytes: &[u8]) -> Result<Self, UuidError> {
        <[u8; 16]>::try_from(bytes)
            .map(Self)
            .map_err(|_| UuidError::ByteLength(bytes.len()))
    }

    /// The UUID as an integer (`UUID.int`).
    #[must_use]
    pub fn as_u128(&self) -> u128 {
        u128::from_be_bytes(self.0)
    }

    /// The hyphenated form in lower case (`str(UUID)`).
    #[must_use]
    pub fn hyphenated(&self) -> String {
        let hex: String = self.0.iter().map(|byte| format!("{byte:02x}")).collect();
        format!(
            "{}-{}-{}-{}-{}",
            &hex[0..8],
            &hex[8..12],
            &hex[12..16],
            &hex[16..20],
            &hex[20..32]
        )
    }
}
