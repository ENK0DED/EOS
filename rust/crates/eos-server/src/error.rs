//! The exceptions of the server functions, as the reference raises them.

use std::fmt;

use eos_numeric::PyException;
use eos_pydantic::value::PyErrorValue;

/// An exception of a server function: its Python class and its message.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Error {
    /// The class name (`RecursionError`, `AttributeError`, `ValueError`,
    /// `NotImplementedError`).
    pub class: &'static str,
    /// `str(exception)`.
    pub message: String,
}

impl Error {
    /// `RecursionError("maximum recursion depth exceeded")`.
    pub(crate) fn recursion() -> Self {
        Self {
            class: "RecursionError",
            message: "maximum recursion depth exceeded".into(),
        }
    }

    /// `RecursionError("maximum recursion depth exceeded" + doing)`, where CPython's C
    /// recursion runs out (`doing`: `" while getting the repr of an object"`).
    pub(crate) fn recursion_while(doing: &str) -> Self {
        Self {
            class: "RecursionError",
            message: format!("maximum recursion depth exceeded{doing}"),
        }
    }

    /// `ValueError` of `str(int)` beyond `sys.get_int_max_str_digits()` (4300).
    pub(crate) fn int_digits() -> Self {
        Self {
            class: "ValueError",
            message: "Exceeds the limit (4300 digits) for integer string conversion; use \
                      sys.set_int_max_str_digits() to increase the limit"
                .into(),
        }
    }

    /// `NotImplementedError(message)`: an input the port does not reproduce.
    pub(crate) fn not_ported(message: String) -> Self {
        Self {
            class: "NotImplementedError",
            message,
        }
    }

    /// The exception a call into eos-pydantic raised (`str()` of an extension object), by
    /// its class; a class this crate does not name is an `Exception`.
    pub(crate) fn raised(raised: &PyErrorValue) -> Self {
        let class = match raised.class.as_str() {
            "ValueError" => "ValueError",
            "TypeError" => "TypeError",
            "OverflowError" => "OverflowError",
            "AttributeError" => "AttributeError",
            "NotImplementedError" => "NotImplementedError",
            "RecursionError" => "RecursionError",
            _ => "Exception",
        };
        Self {
            class,
            message: raised.message.clone(),
        }
    }

    /// `AttributeError(message)`.
    pub(crate) fn attribute(message: impl Into<String>) -> Self {
        Self {
            class: "AttributeError",
            message: message.into(),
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

/// A result of a server function.
pub type Result<T> = std::result::Result<T, Error>;
