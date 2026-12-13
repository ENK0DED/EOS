//! The exceptions of the database code: class, message and `__cause__`.

use std::fmt;

use crate::pickle::PickleError;

/// A Python exception raised by the database code or by a library it calls.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct DbError {
    /// The class (`BadGzipFile`, `EOFError`, `error` of `zlib`, `ValueError`, ...).
    pub class_name: &'static str,
    /// `str(exception)`.
    pub message: String,
    /// `__cause__`.
    pub cause: Option<Box<DbError>>,
    /// Whether it is a refusal of the port (a `NotImplementedError` where Python goes on).
    pub unsupported: bool,
}

/// Result of an operation that can raise.
pub type DbResult<T> = Result<T, DbError>;

impl DbError {
    /// An exception of a class.
    pub fn new(class_name: &'static str, message: impl Into<String>) -> Self {
        Self {
            class_name,
            message: message.into(),
            cause: None,
            unsupported: false,
        }
    }

    /// A refusal of the port.
    pub fn unsupported(what: impl Into<String>) -> Self {
        Self {
            class_name: "NotImplementedError",
            message: format!("Not ported: {}", what.into()),
            cause: None,
            unsupported: true,
        }
    }

    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new("ValueError", message)
    }

    /// `RuntimeError(message)`.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self::new("RuntimeError", message)
    }

    /// `raise self from cause`.
    #[must_use]
    pub fn from_cause(mut self, cause: DbError) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// `except OSError` catches it (`gzip.BadGzipFile` is a subclass of `OSError`).
    pub fn is_os_error(&self) -> bool {
        matches!(
            self.class_name,
            "OSError"
                | "BadGzipFile"
                | "FileNotFoundError"
                | "PermissionError"
                | "IsADirectoryError"
                | "NotADirectoryError"
                | "FileExistsError"
                | "BlockingIOError"
        )
    }
}

impl From<eos_time::error::PyError> for DbError {
    fn from(error: eos_time::error::PyError) -> Self {
        Self {
            class_name: error.kind.name(),
            message: error.message,
            cause: error.cause.map(|cause| Box::new(Self::from(*cause))),
            unsupported: false,
        }
    }
}

impl From<PickleError> for DbError {
    fn from(error: PickleError) -> Self {
        match error {
            PickleError::Raised {
                class_name,
                message,
            } => Self::new(class_name, message),
            PickleError::Python(error) => Self::from(error),
            PickleError::Unsupported(what) => Self::unsupported(what),
        }
    }
}

impl fmt::Display for DbError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for DbError {}

impl eos_numeric::PyException for DbError {
    fn class_name(&self) -> &'static str {
        self.class_name
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        self.cause
            .as_deref()
            .map(|cause| cause as &dyn eos_numeric::PyException)
    }
}
