//! The exceptions pandas raises, as one error type.
//!
//! pandas raises its own classes (`OutOfBoundsDatetime`, `OutOfBoundsTimedelta`,
//! `DateParseError`) beside the built-in ones, and chains many of them (`raise ... from
//! err`). [`PdError`] keeps the class name as `type(error).__name__` gives it, the message
//! and the cause, so a replay compares all three.

use std::fmt;

use eos_time::error::PyError;

/// A Python exception raised by pandas or by the code it calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PdError {
    /// `type(error).__name__`.
    pub class: &'static str,
    /// `str(error)`.
    pub message: String,
    /// `__cause__`.
    pub cause: Option<Box<PdError>>,
}

/// Result of a pandas operation that can raise.
pub type PdResult<T> = Result<T, PdError>;

impl PdError {
    /// An exception of the class `class`.
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        PdError {
            class,
            message: message.into(),
            cause: None,
        }
    }

    /// `raise self from cause`.
    #[must_use]
    pub fn from_cause(mut self, cause: PdError) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `TypeError(message)`.
    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new("TypeError", message)
    }

    /// `OverflowError(message)`.
    pub fn overflow(message: impl Into<String>) -> Self {
        Self::new("OverflowError", message)
    }

    /// `pandas.errors.OutOfBoundsDatetime(message)` (a `ValueError`).
    pub fn oob_datetime(message: impl Into<String>) -> Self {
        Self::new("OutOfBoundsDatetime", message)
    }

    /// `pandas.errors.OutOfBoundsTimedelta(message)` (a `ValueError`).
    pub fn oob_timedelta(message: impl Into<String>) -> Self {
        Self::new("OutOfBoundsTimedelta", message)
    }

    /// `NotImplementedError(message)`.
    pub fn not_implemented(message: impl Into<String>) -> Self {
        Self::new("NotImplementedError", message)
    }

    /// `pandas._libs.tslibs.parsing.DateParseError(message)` (a `ValueError`).
    pub fn date_parse(message: impl Into<String>) -> Self {
        Self::new("DateParseError", message)
    }

    /// `except ValueError` catches it.
    pub fn is_value_error(&self) -> bool {
        matches!(
            self.class,
            "ValueError"
                | "OutOfBoundsDatetime"
                | "OutOfBoundsTimedelta"
                | "DateParseError"
                | "ParserError"
                | "UnicodeDecodeError"
        )
    }

    /// `except OverflowError` catches it (`OutOfBoundsDatetime` is no `OverflowError`).
    pub fn is_overflow_error(&self) -> bool {
        self.class == "OverflowError"
    }
}

impl From<PyError> for PdError {
    fn from(error: PyError) -> Self {
        PdError {
            class: error.kind.name(),
            message: error.message,
            cause: error.cause.map(|cause| Box::new(PdError::from(*cause))),
        }
    }
}

/// `str(exception)`: the message, as [`eos_numeric::PyException`] asks.
impl fmt::Display for PdError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PdError {}

impl eos_numeric::PyException for PdError {
    fn class_name(&self) -> &'static str {
        self.class
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        self.cause
            .as_deref()
            .map(|cause| cause as &dyn eos_numeric::PyException)
    }
}
