//! What the functions of the profiles raise.

use std::fmt;

use eos_numeric::PyException;

/// An exception of the reference, or a state outside parity.
#[derive(Debug, Clone)]
pub enum Error {
    /// A Python exception other than pydantic's: its class and `str()`.
    Py {
        /// The class name (`ValueError`, `FileNotFoundError`, ...).
        class: &'static str,
        /// `str(exception)`.
        message: String,
    },
    /// What pydantic raises: a `ValidationError`, or an exception of a validator.
    Model(eos_pydantic::model::Error),
    /// A result the reference does not define for every machine: an allocation that
    /// Python answers with `MemoryError` or not by the memory of its machine (above
    /// 2^35 bytes), or a value no validated document holds.
    Undefined(String),
}

impl Error {
    /// A Python exception of the given class.
    pub(crate) fn py(class: &'static str, message: impl Into<String>) -> Self {
        Self::Py {
            class,
            message: message.into(),
        }
    }

    /// `ValueError(message)`.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self::py("ValueError", message)
    }

    /// `TypeError(message)`.
    pub(crate) fn type_error(message: impl Into<String>) -> Self {
        Self::py("TypeError", message)
    }

    /// `IndexError(message)`.
    pub(crate) fn index(message: impl Into<String>) -> Self {
        Self::py("IndexError", message)
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Py { message, .. } => f.write_str(message),
            Self::Model(error) => write!(f, "{error}"),
            Self::Undefined(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Py { class, .. } => class,
            Self::Model(eos_pydantic::model::Error::Validation(_)) => "ValidationError",
            Self::Model(eos_pydantic::model::Error::Raised(raised)) => {
                match raised.class.as_str() {
                    "ValueError" => "ValueError",
                    "TypeError" => "TypeError",
                    "AttributeError" => "AttributeError",
                    "AssertionError" => "AssertionError",
                    _ => "Exception",
                }
            }
            Self::Undefined(_) => "Undefined",
        }
    }
}

impl From<eos_pydantic::model::Error> for Error {
    fn from(error: eos_pydantic::model::Error) -> Self {
        Self::Model(error)
    }
}

impl From<eos_numeric::py::ZeroDivisionError> for Error {
    fn from(error: eos_numeric::py::ZeroDivisionError) -> Self {
        Self::py("ZeroDivisionError", error.to_string())
    }
}
