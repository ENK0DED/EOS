//! The exceptions of the residual-load model, as the reference raises them.

use std::fmt;

use eos_numeric::PyException;

/// An exception: its Python class and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The class name (`ValueError`, `KeyError`, `MissingModel`, `RateLimited`, ...).
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

/// The result of the functions of this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// An exception of a class and a message.
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }

    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `KeyError(key)`: the message is the `repr` of the key.
    pub fn key(repr: impl Into<String>) -> Self {
        Self::new("KeyError", repr)
    }

    /// `RuntimeError(message)`.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new("RuntimeError", message)
    }

    /// `OSError(message)`: a file of the port that cannot be read or written.
    pub fn os(message: impl Into<String>) -> Self {
        Self::new("OSError", message)
    }

    /// An error of the gradient boosting.
    pub fn gbm(error: &impl PyException) -> Self {
        Self::new(error.class_name(), error.to_string())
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

impl From<eos_elecprice::error::Error> for Error {
    fn from(error: eos_elecprice::error::Error) -> Self {
        Self::new(error.class, error.message)
    }
}

impl From<eos_requests::error::Error> for Error {
    fn from(error: eos_requests::error::Error) -> Self {
        Self::new(error.class_name(), error.to_string())
    }
}
