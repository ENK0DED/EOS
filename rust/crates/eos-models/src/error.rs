//! Exceptions of the Python reference as an error type.

use std::fmt;

use eos_numeric::py::ZeroDivisionError;

/// A failure of a function of the reference.
///
/// The variants are the Python exceptions the reference raises, and `Display` writes the
/// message of the exception. [`Error::python_type`] names the exception class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// `ValueError` with its message.
    Value(String),
    /// `ZeroDivisionError("division by zero")` of compiled code.
    ZeroDivision,
    /// `ZeroDivisionError("float division by zero")` of a division of Python floats.
    FloatDivisionByZero,
    /// `OverflowError` with its message.
    Overflow(String),
    /// Not an exception: an input for which the result of the reference does not follow
    /// from its source (it depends on the order of a Python set or on the inner steps of
    /// Python's sort). The text says which input.
    Undefined(String),
}

impl Error {
    /// Returns the name of the Python exception class, `None` for [`Error::Undefined`].
    #[must_use]
    pub fn python_type(&self) -> Option<&'static str> {
        match self {
            Self::Value(_) => Some("ValueError"),
            Self::ZeroDivision | Self::FloatDivisionByZero => Some(ZeroDivisionError::NAME),
            Self::Overflow(_) => Some("OverflowError"),
            Self::Undefined(_) => None,
        }
    }

    /// Returns a `ValueError` with the given message.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self::Value(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(message) | Self::Overflow(message) | Self::Undefined(message) => {
                f.write_str(message)
            }
            Self::ZeroDivision => f.write_str("division by zero"),
            Self::FloatDivisionByZero => f.write_str("float division by zero"),
        }
    }
}

impl std::error::Error for Error {}

impl From<ZeroDivisionError> for Error {
    fn from(_: ZeroDivisionError) -> Self {
        Self::ZeroDivision
    }
}

/// Returns the position of a signed index in an axis, as compiled code of the reference
/// finds it: a negative index counts from the end.
///
/// # Panics
///
/// If the index is outside the axis also after that. The compiled reference does not check
/// and reads other memory there.
#[must_use]
pub fn wrapped_index(index: i64, length: usize) -> usize {
    let signed_length = i64::try_from(length).expect("a length fits 64 bits");
    let position = if index < 0 {
        index.wrapping_add(signed_length)
    } else {
        index
    };
    assert!(
        (0..signed_length).contains(&position),
        "index {index} is outside an axis of length {length}; the compiled reference does not \
         check this and reads other memory"
    );
    usize::try_from(position).expect("checked to be in the axis")
}
