//! The exceptions of the reference as one error type: class, `str(exception)` and the
//! chain of `__cause__`.

use std::fmt;
use std::sync::Mutex;

use eos_pydantic::model::Error as ModelError;
use eos_pydantic::serialize::SerializationError;
use eos_pydantic::value::PyErrorValue;

/// A Python exception the reference raises.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyError {
    /// The class, as `type(error).__name__` gives it (`KeyError`, `ValidationError`).
    pub class: &'static str,
    /// `str(error)`. For a `KeyError` this is the `repr` of its message, as Python prints
    /// it.
    pub message: String,
    /// `__cause__`: the exception this one was raised from (`raise ... from e`).
    pub cause: Option<Box<PyError>>,
}

/// The result of a function of the reference that can raise.
pub type PyResult<T> = Result<T, PyError>;

/// The classes the port raises itself, so that their names need no allocation.
const CLASSES: [&str; 20] = [
    "ValueError",
    "TypeError",
    "KeyError",
    "IndexError",
    "AttributeError",
    "RuntimeError",
    "RecursionError",
    "MemoryError",
    "OverflowError",
    "AssertionError",
    "ZeroDivisionError",
    "NotImplementedError",
    "JSONDecodeError",
    "ValidationError",
    "PydanticSerializationError",
    "UnicodeEncodeError",
    "UnicodeDecodeError",
    "LoneSurrogate",
    "Unported",
    "Exception",
];

/// The names of other classes met so far (a validator of a caller may raise any class).
static OTHER_CLASSES: Mutex<Vec<&'static str>> = Mutex::new(Vec::new());

/// Returns the name of an exception class as a `&'static str`.
///
/// Any name passes through: one of `CLASSES`, or another name, which is kept once for
/// the life of the process (a program names few exception classes).
#[must_use]
pub fn class_name(name: &str) -> &'static str {
    if let Some(class) = CLASSES.iter().find(|class| **class == name) {
        return class;
    }
    let mut others = OTHER_CLASSES
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(class) = others.iter().find(|class| **class == name) {
        return class;
    }
    let class: &'static str = Box::leak(name.to_owned().into_boxed_str());
    others.push(class);
    class
}

impl PyError {
    /// An exception of the given class with the given `str`.
    #[must_use]
    pub fn new(class: &'static str, message: impl Into<String>) -> Self {
        Self {
            class,
            message: message.into(),
            cause: None,
        }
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

    /// `IndexError(message)`.
    #[must_use]
    pub fn index(message: impl Into<String>) -> Self {
        Self::new("IndexError", message)
    }

    /// `KeyError(message)`: its `str` is the `repr` of the message.
    #[must_use]
    pub fn key(message: &str) -> Self {
        Self::new("KeyError", eos_time::pystr::repr(message))
    }

    /// `AttributeError(message)`.
    #[must_use]
    pub fn attribute(message: impl Into<String>) -> Self {
        Self::new("AttributeError", message)
    }

    /// A typed error for something the port does not reproduce (see `rust/PORTING.md`):
    /// a value the reference computes from an object the Rust values do not have.
    #[must_use]
    pub fn unported(message: impl Into<String>) -> Self {
        Self::new("Unported", message)
    }

    /// `raise self from cause`.
    #[must_use]
    pub fn from_cause(mut self, cause: Self) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// Returns whether the exception is of the class or a subclass of it, as far as the
    /// classes here go (`except ValueError` also catches `JSONDecodeError`).
    #[must_use]
    pub fn is(&self, class: &str) -> bool {
        self.class == class
            || (class == "ValueError"
                && matches!(self.class, "JSONDecodeError" | "ValidationError"))
            || (class == "Exception" && self.class != "Unported")
    }
}

impl fmt::Display for PyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PyError {}

impl eos_numeric::PyException for PyError {
    fn class_name(&self) -> &'static str {
        self.class
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        self.cause
            .as_deref()
            .map(|cause| cause as &dyn eos_numeric::PyException)
    }
}

impl From<&PyErrorValue> for PyError {
    fn from(error: &PyErrorValue) -> Self {
        Self::new(class_name(&error.class), error.message.clone())
    }
}

impl From<ModelError> for PyError {
    fn from(error: ModelError) -> Self {
        match error {
            ModelError::Validation(error) => Self::new("ValidationError", error.to_string()),
            ModelError::Raised(error) => Self::from(&error),
        }
    }
}

impl From<SerializationError> for PyError {
    fn from(error: SerializationError) -> Self {
        Self::new(class_name(error.class), error.message)
    }
}

impl From<eos_time::error::PyError> for PyError {
    fn from(error: eos_time::error::PyError) -> Self {
        Self::new(class_name(error.kind.name()), error.message)
    }
}

#[cfg(test)]
mod tests {
    use eos_pydantic::value::PyErrorValue;

    use super::{CLASSES, PyError, class_name};

    /// Every class the port names, and any other, keeps its name through the conversions.
    #[test]
    fn exception_classes_keep_their_names() {
        assert_eq!(class_name("UnicodeDecodeError"), "UnicodeDecodeError");
        for class in CLASSES.iter().copied().chain(["SomeOtherError"]) {
            assert_eq!(class_name(class), class);
            let raised = PyErrorValue {
                class: class.to_owned(),
                message: "m".to_owned(),
            };
            assert_eq!(PyError::from(&raised).class, class);
        }
        assert!(std::ptr::eq(
            class_name("SomeOtherError"),
            class_name("SomeOtherError")
        ));
    }
}
