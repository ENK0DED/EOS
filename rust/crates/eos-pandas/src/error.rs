//! The exceptions pandas raises for the misuse the reference can reach.

use std::fmt;

use eos_numeric::PyException;

/// An exception of pandas, or an input whose result the port does not compute.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Error {
    /// `KeyError`; the text is `str(error)`, which quotes the key (`'5'` for `5`).
    Key(String),
    /// `ValueError`.
    Value(String),
    /// `TypeError`.
    Type(String),
    /// `IndexError`.
    Index(String),
    /// `pandas.errors.InvalidIndexError`.
    InvalidIndex(String),
    /// `pandas.errors.IntCastingNaNError` (a `ValueError`).
    IntCastingNaN(String),
    /// `OverflowError`.
    Overflow(String),
    /// `NotImplementedError`, which pandas raises for inputs it refuses by design.
    NotImplemented(String),
    /// An input for which pandas' result depends on code the port does not hold (named
    /// in the text): no exception of the reference.
    NotPorted(String),
}

impl Error {
    /// Returns the `KeyError` of a key: Python shows `str(KeyError(key))`, the `repr` of
    /// the key.
    #[must_use]
    pub fn key(repr: &str) -> Self {
        Self::Key(repr.to_owned())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Key(m)
            | Self::Value(m)
            | Self::Type(m)
            | Self::Index(m)
            | Self::InvalidIndex(m)
            | Self::IntCastingNaN(m)
            | Self::Overflow(m)
            | Self::NotImplemented(m) => f.write_str(m),
            Self::NotPorted(m) => write!(f, "not ported: {m}"),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Key(_) => "KeyError",
            Self::Value(_) => "ValueError",
            Self::Type(_) => "TypeError",
            Self::Index(_) => "IndexError",
            Self::InvalidIndex(_) => "InvalidIndexError",
            Self::IntCastingNaN(_) => "IntCastingNaNError",
            Self::Overflow(_) => "OverflowError",
            Self::NotImplemented(_) => "NotImplementedError",
            Self::NotPorted(_) => "NotPorted",
        }
    }
}
