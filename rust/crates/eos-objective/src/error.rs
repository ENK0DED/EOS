//! Exceptions of the Python reference as an error type.

use std::fmt;

use eos_numeric::py::ZeroDivisionError;
use eos_numeric::{CreateError, PyException, unchecked};

/// A failure of a function of the reference.
///
/// The exceptions of the models and the kernel ([`eos_models::Error`]), and the `KeyError`
/// of a Python dict that the objective looks a battery up in.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An exception of the models or the kernel, or [`eos_models::Error::Undefined`].
    Model(eos_models::Error),
    /// `KeyError` with the message Python gives it: the `repr` of the key (`0`).
    Key(String),
}

impl Error {
    /// Returns the name of the Python exception class, `None` for
    /// [`eos_models::Error::Undefined`].
    #[must_use]
    pub fn python_type(&self) -> Option<&'static str> {
        match self {
            Self::Model(error) => error.python_type(),
            Self::Key(_) => Some("KeyError"),
        }
    }

    /// Returns a `ValueError` with the given message.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self::Model(eos_models::Error::Value(message.into()))
    }

    /// Returns an `IndexError` with the given message.
    pub(crate) fn index(message: impl Into<String>) -> Self {
        Self::Model(eos_models::Error::Index(message.into()))
    }

    /// Returns the `IndexError` of a Python tuple: "tuple index out of range".
    pub(crate) fn tuple_index() -> Self {
        Self::index("tuple index out of range")
    }

    /// Returns a result the reference does not define, see
    /// [`eos_models::Error::Undefined`].
    pub(crate) fn undefined(message: impl Into<String>) -> Self {
        Self::Model(eos_models::Error::Undefined(message.into()))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Model(error) => error.fmt(f),
            Self::Key(key) => f.write_str(key),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    /// Returns the class of the Python exception. An undefined result is no exception of
    /// the reference: its name here equals no recorded class.
    fn class_name(&self) -> &'static str {
        self.python_type().unwrap_or("Undefined")
    }
}

impl From<eos_models::Error> for Error {
    fn from(error: eos_models::Error) -> Self {
        Self::Model(error)
    }
}

impl From<ZeroDivisionError> for Error {
    fn from(error: ZeroDivisionError) -> Self {
        Self::Model(error.into())
    }
}

impl From<unchecked::Error> for Error {
    fn from(error: unchecked::Error) -> Self {
        Self::Model(error.into())
    }
}

impl From<CreateError> for Error {
    fn from(error: CreateError) -> Self {
        Self::Model(error.into())
    }
}

/// Returns a non-negative index of a numpy array as Python code reads it: checked, with
/// numpy's `IndexError` ("index 3 is out of bounds for axis 0 with size 1").
pub(crate) fn numpy_index(index: usize, length: usize) -> Result<usize, Error> {
    Ok(eos_models::error::numpy_index(index, length, 0)?)
}

/// Returns an element of a Python tuple, or its `IndexError`: an index beyond 64 bits
/// signed does not fit an index-sized integer, and Python says so first.
pub(crate) fn tuple_item<T>(items: &[T], index: usize) -> Result<&T, Error> {
    if i64::try_from(index).is_err() {
        return Err(Error::index("cannot fit 'int' into an index-sized integer"));
    }
    items.get(index).ok_or_else(Error::tuple_index)
}
