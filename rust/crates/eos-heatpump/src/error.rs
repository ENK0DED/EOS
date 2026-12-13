//! The exceptions of `akkudoktoreos/devices/heatpump.py`.

use std::fmt;

use eos_coremodel::error::PyError;
use eos_numeric::py::ZeroDivisionError;
use eos_pydantic::errors::ValidationError;
use eos_pydantic::model::Error as ModelError;

/// An exception the reference raises, or the typed refusal of the port.
#[derive(Debug, Clone)]
pub enum Error {
    /// A `ValueError` the module raises with this text.
    Value(String),
    /// The `ValidationError` of a model the reference builds (a result whose number is not
    /// finite, a profile of the catalog that does not validate).
    Validation(ValidationError),
    /// Any other exception of the operations of the reference: `ZeroDivisionError`,
    /// `IndexError` and `ValueError` of `max()`, the errors of reading and decoding the
    /// catalog, an exception a validator raises.
    Py(PyError),
    /// What the port does not reproduce (`rust/PORTING.md`, section `eos-heatpump`): an
    /// input whose answer in Python depends on the addresses of objects (a NaN in a set
    /// whose order reaches the result), or an instance built by `model_construct` whose
    /// attributes the typed structs do not hold. The class name is `Unported`.
    Unported(String),
}

/// The result of a function of the reference.
pub type Result<T> = std::result::Result<T, Error>;

impl Error {
    /// `ValueError(message)`.
    #[must_use]
    pub fn value(message: impl Into<String>) -> Self {
        Self::Value(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(message) | Self::Unported(message) => f.write_str(message),
            Self::Validation(error) => write!(f, "{error}"),
            Self::Py(error) => write!(f, "{error}"),
        }
    }
}

impl std::error::Error for Error {}

impl eos_numeric::PyException for Error {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Value(_) => "ValueError",
            Self::Validation(_) => "ValidationError",
            Self::Py(error) => error.class,
            Self::Unported(_) => "Unported",
        }
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        match self {
            Self::Py(error) => eos_numeric::PyException::cause(error),
            _ => None,
        }
    }
}

impl From<ModelError> for Error {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Validation(error) => Self::Validation(error),
            ModelError::Raised(raised) if raised.class == "Unported" => {
                Self::Unported(raised.message)
            }
            ModelError::Raised(raised) => Self::Py(PyError::from(&raised)),
        }
    }
}

impl From<PyError> for Error {
    fn from(error: PyError) -> Self {
        if error.class == "Unported" {
            Self::Unported(error.message)
        } else {
            Self::Py(error)
        }
    }
}

impl From<ZeroDivisionError> for Error {
    fn from(error: ZeroDivisionError) -> Self {
        Self::Py(PyError::new("ZeroDivisionError", error.to_string()))
    }
}

impl From<eos_time::error::PyError> for Error {
    fn from(error: eos_time::error::PyError) -> Self {
        Self::Py(PyError::from(error))
    }
}

impl From<eos_numeric::math::MathError> for Error {
    fn from(error: eos_numeric::math::MathError) -> Self {
        Self::Py(PyError::new(
            eos_numeric::PyException::class_name(&error),
            error.to_string(),
        ))
    }
}
