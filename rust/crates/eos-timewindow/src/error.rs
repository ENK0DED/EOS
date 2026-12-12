//! The exceptions of the reference as one error type.

use std::fmt;

use eos_numeric::CreateError;
use eos_numeric::PyException;
use eos_time::error::{Kind, PyError};
use eos_time::pystr;

/// An exception the reference raises: its class and `str()` of it.
#[derive(Clone, Debug, PartialEq)]
pub enum Error {
    /// An exception of Python's built-ins, of the standard library or of eos-time (class,
    /// message and cause).
    Py(PyError),
    /// `babel.core.UnknownLocaleError(identifier)`: `str()` is `unknown locale {identifier!r}`.
    UnknownLocale(String),
    /// The `ValueError` of `np.zeros` for a shape numpy refuses (or the memory bound of
    /// `eos-numeric`, which is no exception of the reference).
    Array(CreateError),
}

/// A result of the port.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::Py(PyError::value(message))
    }

    /// An exception of the given class.
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self::Py(PyError::new(kind, message))
    }

    /// `except ValueError` catches it (pydantic wraps such an error of a validator in its
    /// `ValidationError`; every other exception passes through).
    pub fn is_value_error(&self) -> bool {
        match self {
            Self::Py(e) => e.is_value_error(),
            Self::UnknownLocale(_) => false,
            Self::Array(e) => !matches!(e, CreateError::Memory { .. }),
        }
    }
}

impl From<PyError> for Error {
    fn from(error: PyError) -> Self {
        Self::Py(error)
    }
}

impl From<CreateError> for Error {
    fn from(error: CreateError) -> Self {
        Self::Array(error)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Py(e) => e.fmt(f),
            Self::UnknownLocale(identifier) => {
                write!(f, "unknown locale {}", pystr::repr(identifier))
            }
            Self::Array(e) => e.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Py(e) => e.class_name(),
            Self::UnknownLocale(_) => "UnknownLocaleError",
            Self::Array(e) => e.class_name(),
        }
    }

    fn cause(&self) -> Option<&dyn PyException> {
        match self {
            Self::Py(e) => PyException::cause(e),
            _ => None,
        }
    }
}
