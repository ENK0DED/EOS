//! The exceptions of the thermal functions, as the reference raises them.

use std::fmt;

use eos_numeric::PyException;
use eos_pydantic::errors::ValidationError;
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::value::PyErrorValue;

/// An exception of a thermal function: its class and its message.
#[derive(Debug, Clone)]
pub enum Error {
    /// `ValueError(message)`.
    Value(String),
    /// `TypeError(message)`.
    Type(String),
    /// The `ValidationError` of a model the function builds from its results.
    Validation(ValidationError),
    /// Any other exception, by its class name.
    Other {
        /// The class name (`ZeroDivisionError`, `OverflowError`, `NotImplementedError`).
        class: &'static str,
        /// `str(exception)`.
        message: String,
    },
}

impl Error {
    /// `ValueError(message)`.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self::Value(message.into())
    }

    /// The exception an error of another crate stands for.
    pub(crate) fn from_exception(error: &dyn PyException) -> Self {
        match error.class_name() {
            "ValueError" => Self::Value(error.to_string()),
            "TypeError" => Self::Type(error.to_string()),
            class => Self::Other {
                class,
                message: error.to_string(),
            },
        }
    }

    /// The error of building a model.
    pub(crate) fn from_model(error: ModelError) -> Self {
        match error {
            ModelError::Validation(error) => Self::Validation(error),
            ModelError::Raised(raised) => Self::raised(&raised),
        }
    }

    /// An exception that a validator function raised.
    pub(crate) fn raised(raised: &PyErrorValue) -> Self {
        let class = match raised.class.as_str() {
            "ValueError" => return Self::Value(raised.message.clone()),
            "TypeError" => return Self::Type(raised.message.clone()),
            "AttributeError" => "AttributeError",
            "AssertionError" => "AssertionError",
            "ZeroDivisionError" => "ZeroDivisionError",
            "OverflowError" => "OverflowError",
            "NotImplementedError" => "NotImplementedError",
            "RecursionError" => "RecursionError",
            _ => "Exception",
        };
        Self::Other {
            class,
            message: raised.message.clone(),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(message) | Self::Type(message) | Self::Other { message, .. } => {
                f.write_str(message)
            }
            Self::Validation(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Value(_) => "ValueError",
            Self::Type(_) => "TypeError",
            Self::Validation(_) => "ValidationError",
            Self::Other { class, .. } => class,
        }
    }
}

impl From<eos_numeric::py::ZeroDivisionError> for Error {
    fn from(error: eos_numeric::py::ZeroDivisionError) -> Self {
        Self::from_exception(&error)
    }
}

impl From<eos_time::error::PyError> for Error {
    fn from(error: eos_time::error::PyError) -> Self {
        Self::from_exception(&error)
    }
}

/// The result of a thermal function.
pub type Result<T> = std::result::Result<T, Error>;
