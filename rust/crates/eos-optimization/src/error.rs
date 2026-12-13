//! Exceptions of the Python reference as an error type.

use std::fmt;

use eos_numeric::PyException;

/// A failure of a function of the reference: the class of the Python exception and its
/// message (`str(exception)`).
///
/// The errors of the crates this one builds on keep their class
/// ([`PyException::class_name`]); `Undefined` stands for a state outside the parity bar
/// (an input no installation produces: a size beyond the machine, an index beyond 64
/// bits) and equals no recorded class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// Name of the Python exception class.
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

impl Error {
    /// Returns an error of a class with a message.
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }

    /// Returns a `ValueError`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// Returns a `KeyError` of a key (`str(KeyError('x'))` is `'x'`).
    pub fn key(key: &str) -> Self {
        Self::new("KeyError", format!("'{key}'"))
    }

    /// Returns the error of the port for an input outside the parity bar.
    pub fn undefined(message: impl Into<String>) -> Self {
        Self::new("Undefined", message)
    }

    /// Returns the error of any exception of another crate, with its class.
    pub fn of(error: &impl PyException) -> Self {
        Self::new(error.class_name(), error.to_string())
    }

    /// Whether the error is a `ValueError` or one of its subclasses: what an `except
    /// ValueError` of the reference catches.
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        matches!(
            self.class,
            "ValueError"
                | "BatteryResolutionError"
                | "BatterySocRangeError"
                | "InverterResolutionError"
                | "ApplianceDoesNotFitError"
                | "LegacyRepresentationError"
                | "ParserError"
                | "InvalidTimezone"
                | "NonExistingTime"
                | "AmbiguousTime"
                | "UnicodeError"
                | "UnicodeDecodeError"
                | "UnicodeEncodeError"
        )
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
        Self::new(error.kind.name(), error.message)
    }
}

impl From<eos_search::Error> for Error {
    fn from(error: eos_search::Error) -> Self {
        Self::of(&error)
    }
}

impl From<eos_objective::Error> for Error {
    fn from(error: eos_objective::Error) -> Self {
        Self::of(&error)
    }
}

impl From<eos_models::Error> for Error {
    fn from(error: eos_models::Error) -> Self {
        Self::of(&error)
    }
}

/// Result of the crate.
pub type Result<T> = std::result::Result<T, Error>;

impl From<eos_coremodel::error::PyError> for Error {
    fn from(error: eos_coremodel::error::PyError) -> Self {
        Self::of(&error)
    }
}

impl From<eos_pydantic::model::Error> for Error {
    fn from(error: eos_pydantic::model::Error) -> Self {
        Self::of(&eos_coremodel::error::PyError::from(error))
    }
}

impl From<eos_appliance::appliancescheduling::Error> for Error {
    fn from(error: eos_appliance::appliancescheduling::Error) -> Self {
        Self::of(&error)
    }
}

impl From<eos_data::DataError> for Error {
    fn from(error: eos_data::DataError) -> Self {
        let class = match error.class.as_str() {
            "KeyError" => "KeyError",
            "TypeError" => "TypeError",
            "ValueError" => "ValueError",
            "ValidationError" => "ValidationError",
            "OverflowError" => "OverflowError",
            "MemoryError" => "MemoryError",
            "SystemError" => "SystemError",
            "RecursionError" => "RecursionError",
            _ => "RuntimeError",
        };
        Self::new(class, error.py_str())
    }
}
