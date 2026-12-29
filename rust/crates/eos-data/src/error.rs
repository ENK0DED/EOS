//! The exceptions the data layer raises, as class and message.
//!
//! The Python reference raises built-in exceptions (`KeyError`, `ValueError`,
//! `TypeError`, `RuntimeError`, `NotImplementedError`, `ZeroDivisionError`) and the
//! `ValidationError` of pydantic. A [`DataError`] keeps the class name and the message
//! (the first argument of the exception); [`DataError::py_str`] is `str(exception)`, which
//! the REST layer puts into its answers.

use std::fmt;

use eos_pydantic::errors::ValidationError;
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::value::PyErrorValue;
use eos_time::error::PyError;

/// An exception of the reference: its class and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DataError {
    /// The Python class name (`KeyError`, `ValueError`, `ValidationError`, ...).
    pub class: String,
    /// The message: the first argument of the exception (for a `ValidationError` its
    /// `str()`).
    pub message: String,
    /// `str(__cause__)` where a caller reports it instead of the message.
    pub cause: Option<String>,
    /// The message for a log, if [`Self::message`] quotes a text from outside.
    pub told: Option<String>,
}

/// The result of the data layer.
pub type Result<T> = std::result::Result<T, DataError>;

impl DataError {
    /// An exception of the given class.
    #[must_use]
    pub fn new(class: &str, message: impl Into<String>) -> Self {
        Self {
            class: class.to_owned(),
            message: message.into(),
            cause: None,
            told: None,
        }
    }

    /// What a log may say instead of the message.
    #[must_use]
    pub fn told_as(mut self, text: impl Into<String>) -> Self {
        self.told = Some(text.into());
        self
    }

    /// The error without quoted texts, for a caller that logs it.
    #[must_use]
    pub fn untold(self) -> Self {
        match self.told {
            Some(text) => Self::new(&self.class, text),
            None => self,
        }
    }

    /// `raise self from cause`.
    #[must_use]
    pub fn caused_by(mut self, cause: &Self) -> Self {
        self.cause = Some(cause.py_str());
        self
    }

    /// `KeyError(message)`.
    #[must_use]
    pub fn key(message: impl Into<String>) -> Self {
        Self::new("KeyError", message)
    }

    /// `ValueError(message)`.
    #[must_use]
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `TypeError(message)`.
    #[must_use]
    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new("TypeError", message)
    }

    /// `RuntimeError(message)`.
    #[must_use]
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new("RuntimeError", message)
    }

    /// `NotImplementedError(message)`.
    #[must_use]
    pub fn not_implemented(message: impl Into<String>) -> Self {
        Self::new("NotImplementedError", message)
    }

    /// A limit of the port: an input the port refuses where Python would build objects
    /// without bound or rely on library internals (documented in `rust/PORTING.md`).
    #[must_use]
    pub fn not_supported(message: impl Into<String>) -> Self {
        Self::new("NotSupported", message)
    }

    /// Whether the exception is an instance of `ValueError` (a `ValidationError` is one).
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        matches!(
            self.class.as_str(),
            "ValueError"
                | "ValidationError"
                | "ParserError"
                | "JSONDecodeError"
                | "InvalidTimezone"
                | "NonExistingTime"
                | "AmbiguousTime"
                | "BatteryResolutionError"
                | "BatterySocRangeError"
                | "UnicodeDecodeError"
        )
    }

    /// Whether the exception is an instance of `TypeError`.
    #[must_use]
    pub fn is_type_error(&self) -> bool {
        self.class == "TypeError"
    }

    /// Whether the exception is a `KeyError`.
    #[must_use]
    pub fn is_key_error(&self) -> bool {
        self.class == "KeyError"
    }

    /// `str(exception)`: the message, for a `KeyError` its `repr`.
    #[must_use]
    pub fn py_str(&self) -> String {
        if self.class == "KeyError" {
            eos_time::pystr::repr(&self.message)
        } else {
            self.message.clone()
        }
    }

    /// A `ValidationError` of pydantic.
    #[must_use]
    pub fn validation(error: &ValidationError) -> Self {
        Self::new("ValidationError", error.to_string())
    }

    /// An outcome of a pydantic model call.
    #[must_use]
    pub fn from_model(error: ModelError) -> Self {
        match error {
            ModelError::Validation(error) => Self::validation(&error),
            ModelError::Raised(raised) => Self::from_value_error(&raised),
        }
    }

    /// An exception of `eos-coremodel` (its `KeyError` message is already the `repr`).
    #[must_use]
    pub fn from_core(error: eos_coremodel::error::PyError) -> Self {
        Self::new(error.class, error.message)
    }

    /// An exception object of eos-pydantic.
    #[must_use]
    pub fn from_value_error(error: &PyErrorValue) -> Self {
        Self::new(&error.class, error.message.clone())
    }
}

impl From<PyError> for DataError {
    fn from(error: PyError) -> Self {
        Self::new(error.kind.name(), error.message)
    }
}

impl From<eos_measurement::Error> for DataError {
    fn from(error: eos_measurement::Error) -> Self {
        Self::new(error.class, error.message)
    }
}

impl fmt::Display for DataError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.py_str())
    }
}

impl std::error::Error for DataError {}

impl eos_numeric::PyException for DataError {
    fn class_name(&self) -> &'static str {
        // A provider can return an arbitrary class name. Keep its complete name
        // in self.class even when the static PyException interface cannot name it.
        const CLASSES: &[&str] = &[
            "KeyError",
            "TypeError",
            "ValueError",
            "RuntimeError",
            "ValidationError",
            "AttributeError",
            "OverflowError",
            "ZeroDivisionError",
            "IndexError",
            "NotImplementedError",
            "NotSupported",
            "RecursionError",
            "JSONDecodeError",
            "ParserError",
            "InvalidTimezone",
            "NonExistingTime",
            "AmbiguousTime",
            "ZoneInfoNotFoundError",
            "PendulumException",
            "UnicodeDecodeError",
            "OSError",
            "DatabaseError",
            "IntegrityError",
            "OperationalError",
            "InterfaceError",
            "InternalError",
            "ProgrammingError",
            "DataError",
            "MemoryError",
            "EOFError",
            "UnpicklingError",
            "BadGzipFile",
            "PermissionError",
            "FileNotFoundError",
            "IsADirectoryError",
            "NotADirectoryError",
            "BatteryResolutionError",
            "BatterySocRangeError",
        ];
        CLASSES
            .iter()
            .copied()
            .find(|name| *name == self.class)
            .unwrap_or("Exception")
    }
}

impl From<eos_database::error::DbError> for DataError {
    fn from(error: eos_database::error::DbError) -> Self {
        Self::new(error.class_name, error.message)
    }
}

impl From<eos_database::pickle::PickleError> for DataError {
    fn from(error: eos_database::pickle::PickleError) -> Self {
        eos_database::error::DbError::from(error).into()
    }
}
