//! `SettingsError` (`pydantic_settings/exceptions.py`) and the other exceptions a settings
//! class raises while it collects and validates its values.

use std::fmt;

use eos_numeric::PyException;
use eos_pydantic::errors::ValidationError;
use eos_pydantic::model::Error as ModelError;
use eos_pydantic::serialize::SerializationError;
use eos_pydantic::value::PyErrorValue;

use crate::pyjson::JsonError;

/// An exception of Python's built-in classes with its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyError {
    /// The class: `TypeError`, `ValueError`, `AttributeError`, `UnicodeDecodeError`,
    /// `PermissionError`, `FileNotFoundError`, `OSError`, `RuntimeError`.
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

impl PyError {
    /// Returns an exception of the given class.
    #[must_use]
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
        }
    }
}

/// What a settings class raises.
#[derive(Debug, Clone)]
pub enum Error {
    /// `SettingsError(message)` raised `from` the exception in `cause`.
    Settings {
        /// `str(error)`.
        message: String,
        /// `error.__cause__`.
        cause: Option<Box<Error>>,
    },
    /// The `ValidationError` of the final validation.
    Validation(ValidationError),
    /// An exception a validator function of the model raised.
    Raised(PyErrorValue),
    /// What `json.loads` raised: `JSONDecodeError`, `ValueError`, `RecursionError`.
    Json(JsonError),
    /// `PydanticSerializationError` of a dump (init values with
    /// `nested_model_default_partial_update`).
    Serialization(SerializationError),
    /// A built-in exception.
    Py(PyError),
    /// A feature of pydantic-settings the port leaves out (`rust/PORTING.md`), or a part of
    /// EOS that another package ports; the text names it.
    NotPorted(&'static str),
    /// A path in Python's result whose name is not UTF-8: Python holds it as a `str` with
    /// surrogates (`surrogateescape`), which a `String` cannot. The path holds the bytes;
    /// what Python does on disk before it returns is done.
    NotUtf8Path(std::path::PathBuf),
}

impl Error {
    /// `SettingsError(message)` without a cause.
    #[must_use]
    pub fn settings(message: impl Into<String>) -> Self {
        Self::Settings {
            message: message.into(),
            cause: None,
        }
    }

    /// Returns whether Python's exception is an instance of `ValueError`.
    #[must_use]
    pub fn is_value_error(&self) -> bool {
        match self {
            Self::Settings { .. } | Self::Validation(_) => true,
            Self::Json(error) => error.is_value_error(),
            Self::Py(error) => matches!(error.class, "ValueError" | "UnicodeDecodeError"),
            Self::Raised(error) => error.class == "ValueError",
            Self::Serialization(_) | Self::NotPorted(_) | Self::NotUtf8Path(_) => false,
        }
    }
}

impl From<JsonError> for Error {
    fn from(error: JsonError) -> Self {
        Self::Json(error)
    }
}

impl From<PyError> for Error {
    fn from(error: PyError) -> Self {
        Self::Py(error)
    }
}

impl From<SerializationError> for Error {
    fn from(error: SerializationError) -> Self {
        Self::Serialization(error)
    }
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Validation(error) => Self::Validation(error),
            ModelError::Raised(error) => Self::Raised(error),
        }
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Settings { message, .. } => f.write_str(message),
            Self::Validation(error) => write!(f, "{error}"),
            Self::Raised(error) => f.write_str(&error.message),
            Self::Json(error) => write!(f, "{error}"),
            Self::Serialization(error) => write!(f, "{error}"),
            Self::Py(error) => f.write_str(&error.message),
            Self::NotPorted(what) => write!(f, "not ported: {what}"),
            Self::NotUtf8Path(path) => write!(
                f,
                "a path that is not UTF-8: {}",
                crate::fs::repr(path.as_os_str())
            ),
        }
    }
}

impl std::error::Error for Error {}

/// The class of an exception that a validator raised, as the `&'static str` of
/// [`PyException::class_name`]: each name the process meets is kept once.
fn class_name(class: &str) -> &'static str {
    static NAMES: std::sync::Mutex<Vec<&'static str>> = std::sync::Mutex::new(Vec::new());
    let mut names = NAMES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(name) = names.iter().find(|name| **name == class) {
        return name;
    }
    let name: &'static str = Box::leak(class.to_owned().into_boxed_str());
    names.push(name);
    name
}

impl PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Settings { .. } => "SettingsError",
            Self::Validation(_) => "ValidationError",
            Self::Raised(error) => class_name(&error.class),
            Self::Json(error) => error.class_name(),
            Self::Serialization(error) => error.class_name(),
            Self::Py(error) => error.class,
            Self::NotPorted(_) => "NotPorted",
            Self::NotUtf8Path(_) => "NotUtf8Path",
        }
    }

    fn cause(&self) -> Option<&dyn PyException> {
        match self {
            Self::Settings {
                cause: Some(cause), ..
            } => Some(cause.as_ref()),
            _ => None,
        }
    }
}
