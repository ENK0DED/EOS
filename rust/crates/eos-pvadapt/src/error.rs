//! The exceptions of the adaptive PV correction, as the reference raises them.

use std::fmt;

use eos_numeric::PyException;

/// An exception of the adaptive PV correction: its Python class and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The class name (`ValueError`, `RuntimeError`, `LinAlgError`, ...).
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

impl Error {
    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self {
            class: "ValueError",
            message: message.into(),
        }
    }

    /// `RuntimeError(message)`.
    pub fn runtime(message: impl Into<String>) -> Self {
        Self {
            class: "RuntimeError",
            message: message.into(),
        }
    }

    /// `numpy.linalg.LinAlgError("Singular matrix")` of `np.linalg.solve`.
    #[must_use]
    pub fn singular() -> Self {
        Self {
            class: "LinAlgError",
            message: "Singular matrix".into(),
        }
    }

    /// An error of the port's own for an input outside what the reference reads (a
    /// damaged payload, a size beyond the bounds of the port).
    pub fn port(message: impl Into<String>) -> Self {
        Self {
            class: "PortError",
            message: message.into(),
        }
    }

    /// The exception an error of another crate stands for.
    pub fn from_exception(error: &dyn PyException) -> Self {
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

impl From<eos_measurement::Error> for Error {
    fn from(error: eos_measurement::Error) -> Self {
        Self::from_exception(&error)
    }
}

/// The result of the functions of this crate.
pub type Result<T> = std::result::Result<T, Error>;

impl From<eos_data::DataError> for Error {
    fn from(error: eos_data::DataError) -> Self {
        Self {
            class: match error.class.as_str() {
                "ValueError" => "ValueError",
                "TypeError" => "TypeError",
                "KeyError" => "KeyError",
                "ValidationError" => "ValidationError",
                _ => "RuntimeError",
            },
            message: error.message,
        }
    }
}
impl From<eos_database::error::DbError> for Error {
    fn from(error: eos_database::error::DbError) -> Self {
        Self {
            class: error.class_name,
            message: error.message,
        }
    }
}
