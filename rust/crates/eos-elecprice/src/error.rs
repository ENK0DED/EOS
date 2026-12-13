//! The exceptions of the calibration functions, as the reference raises them.

use std::fmt;

use eos_numeric::PyException;

/// An exception of a calibration function: its Python class and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The class name (`ValueError`, `OverflowError`, `ZeroDivisionError`, ...).
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

impl Error {
    /// `ValueError(message)`.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self {
            class: "ValueError",
            message: message.into(),
        }
    }

    /// `TypeError(message)`.
    pub(crate) fn type_error(message: impl Into<String>) -> Self {
        Self {
            class: "TypeError",
            message: message.into(),
        }
    }

    /// `AttributeError(message)`.
    pub(crate) fn attribute(message: impl Into<String>) -> Self {
        Self {
            class: "AttributeError",
            message: message.into(),
        }
    }

    /// `KeyError(key)`: its message is the `repr` of the key.
    pub(crate) fn key(repr: impl Into<String>) -> Self {
        Self {
            class: "KeyError",
            message: repr.into(),
        }
    }

    /// `NotImplementedError(message)`: an input this port refuses where Python returns.
    pub(crate) fn not_ported(message: impl Into<String>) -> Self {
        Self {
            class: "NotImplementedError",
            message: message.into(),
        }
    }

    /// `OverflowError(message)`.
    pub(crate) fn overflow(message: impl Into<String>) -> Self {
        Self {
            class: "OverflowError",
            message: message.into(),
        }
    }

    /// `OverflowError("int too large to convert to float")` of `float(int)`.
    pub(crate) fn int_too_large() -> Self {
        Self {
            class: "OverflowError",
            message: "int too large to convert to float".into(),
        }
    }

    /// The exception an error of another crate stands for.
    pub(crate) fn from_exception(error: &dyn PyException) -> Self {
        Self {
            class: error.class_name(),
            message: error.to_string(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        self.class
    }
}

impl From<eos_time::error::PyError> for Error {
    fn from(error: eos_time::error::PyError) -> Self {
        Self::from_exception(&error)
    }
}

impl From<eos_numeric::py::ZeroDivisionError> for Error {
    fn from(error: eos_numeric::py::ZeroDivisionError) -> Self {
        Self::from_exception(&error)
    }
}

/// A result of a calibration function.
pub type Result<T> = std::result::Result<T, Error>;
