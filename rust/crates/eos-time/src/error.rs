//! Python exceptions of the reference as one error type.
//!
//! The reference catches exceptions by class (`except ValueError`, `except ParserError`,
//! `except Exception`), so the port keeps the class of every error it raises, not only the
//! message. `PyError::kind` names the class as `type(error).__name__` gives it; the methods
//! `is_value_error` and friends answer the `except` clauses of the reference.

use std::fmt;

/// The exception classes the reference raises.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Kind {
    /// `ValueError`.
    ValueError,
    /// `TypeError`.
    TypeError,
    /// `OverflowError`.
    OverflowError,
    /// `AttributeError`.
    AttributeError,
    /// `KeyError`.
    KeyError,
    /// `IndexError`.
    IndexError,
    /// `RuntimeError`.
    RuntimeError,
    /// `NotImplementedError` (a `RuntimeError`).
    NotImplementedError,
    /// `pendulum.parsing.exceptions.ParserError` (a `ValueError`).
    ParserError,
    /// `dateutil.parser.ParserError` (a `ValueError`); the same class name as pendulum's.
    DateutilParserError,
    /// `pendulum.tz.exceptions.InvalidTimezone` (a `ValueError`).
    InvalidTimezone,
    /// `pendulum.tz.exceptions.NonExistingTime` (a `ValueError`).
    NonExistingTime,
    /// `pendulum.tz.exceptions.AmbiguousTime` (a `ValueError`).
    AmbiguousTime,
    /// `zoneinfo.ZoneInfoNotFoundError` (a `KeyError`).
    ZoneInfoNotFoundError,
    /// `pendulum.exceptions.PendulumException` (an `Exception`).
    PendulumException,
    /// `struct.error` (class name `error`).
    StructError,
    /// `UnicodeDecodeError` (a `ValueError`).
    UnicodeDecodeError,
    /// `AssertionError`.
    AssertionError,
    /// `OSError`.
    OsError,
    /// `FileNotFoundError` (an `OSError`).
    FileNotFoundError,
    /// `PermissionError` (an `OSError`).
    PermissionError,
    /// `IsADirectoryError` (an `OSError`).
    IsADirectoryError,
    /// `NotADirectoryError` (an `OSError`).
    NotADirectoryError,
    /// `FileExistsError` (an `OSError`).
    FileExistsError,
    /// `BlockingIOError` (an `OSError`).
    BlockingIOError,
    /// `ChildProcessError` (an `OSError`).
    ChildProcessError,
    /// `BrokenPipeError` (an `OSError`).
    BrokenPipeError,
    /// `ConnectionAbortedError` (an `OSError`).
    ConnectionAbortedError,
    /// `ConnectionRefusedError` (an `OSError`).
    ConnectionRefusedError,
    /// `ConnectionResetError` (an `OSError`).
    ConnectionResetError,
    /// `InterruptedError` (an `OSError`).
    InterruptedError,
    /// `ProcessLookupError` (an `OSError`).
    ProcessLookupError,
    /// `TimeoutError` (an `OSError`).
    TimeoutError,
    /// `decimal.InvalidOperation` (an `ArithmeticError`).
    InvalidOperation,
    /// `MemoryError`.
    MemoryError,
    /// `re.PatternError` (`re.error`).
    PatternError,
    /// `ZeroDivisionError`.
    ZeroDivisionError,
    /// No Python class: the reference never returns for this input (it loops for ever).
    DoesNotReturn,
}

impl Kind {
    /// The class name, as `type(error).__name__` returns it.
    pub fn name(self) -> &'static str {
        match self {
            Kind::ValueError => "ValueError",
            Kind::TypeError => "TypeError",
            Kind::OverflowError => "OverflowError",
            Kind::AttributeError => "AttributeError",
            Kind::KeyError => "KeyError",
            Kind::IndexError => "IndexError",
            Kind::RuntimeError => "RuntimeError",
            Kind::NotImplementedError => "NotImplementedError",
            Kind::ParserError | Kind::DateutilParserError => "ParserError",
            Kind::InvalidTimezone => "InvalidTimezone",
            Kind::NonExistingTime => "NonExistingTime",
            Kind::AmbiguousTime => "AmbiguousTime",
            Kind::ZoneInfoNotFoundError => "ZoneInfoNotFoundError",
            Kind::PendulumException => "PendulumException",
            Kind::StructError => "error",
            Kind::UnicodeDecodeError => "UnicodeDecodeError",
            Kind::AssertionError => "AssertionError",
            Kind::OsError => "OSError",
            Kind::FileNotFoundError => "FileNotFoundError",
            Kind::PermissionError => "PermissionError",
            Kind::IsADirectoryError => "IsADirectoryError",
            Kind::NotADirectoryError => "NotADirectoryError",
            Kind::FileExistsError => "FileExistsError",
            Kind::BlockingIOError => "BlockingIOError",
            Kind::ChildProcessError => "ChildProcessError",
            Kind::BrokenPipeError => "BrokenPipeError",
            Kind::ConnectionAbortedError => "ConnectionAbortedError",
            Kind::ConnectionRefusedError => "ConnectionRefusedError",
            Kind::ConnectionResetError => "ConnectionResetError",
            Kind::InterruptedError => "InterruptedError",
            Kind::ProcessLookupError => "ProcessLookupError",
            Kind::TimeoutError => "TimeoutError",
            Kind::InvalidOperation => "InvalidOperation",
            Kind::MemoryError => "MemoryError",
            Kind::PatternError => "PatternError",
            Kind::ZeroDivisionError => "ZeroDivisionError",
            Kind::DoesNotReturn => "DoesNotReturn",
        }
    }
}

/// A Python exception: its class, `str(exception)` and its `__cause__` (`raise ... from`).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PyError {
    /// Class of the exception.
    pub kind: Kind,
    /// `str(exception)`.
    pub message: String,
    /// `__cause__`: the exception this one was raised from.
    pub cause: Option<Box<PyError>>,
}

/// Result of an operation of the reference that can raise.
pub type PyResult<T> = Result<T, PyError>;

impl PyError {
    /// An exception of the given class.
    pub fn new(kind: Kind, message: impl Into<String>) -> Self {
        Self {
            kind,
            message: message.into(),
            cause: None,
        }
    }

    /// `raise self from cause`.
    #[must_use]
    pub fn from_cause(mut self, cause: PyError) -> Self {
        self.cause = Some(Box::new(cause));
        self
    }

    /// `ValueError(message)`.
    pub fn value(message: impl Into<String>) -> Self {
        Self::new(Kind::ValueError, message)
    }

    /// `TypeError(message)`.
    pub fn type_error(message: impl Into<String>) -> Self {
        Self::new(Kind::TypeError, message)
    }

    /// `OverflowError(message)`.
    pub fn overflow(message: impl Into<String>) -> Self {
        Self::new(Kind::OverflowError, message)
    }

    /// A `KeyError` subclass raised with one argument: `str()` is the `repr` of the argument.
    pub fn key(kind: Kind, arg: &str) -> Self {
        Self::new(kind, crate::pystr::repr(arg))
    }

    /// `pendulum.parsing.exceptions.ParserError(message)`.
    pub fn parser(message: impl Into<String>) -> Self {
        Self::new(Kind::ParserError, message)
    }

    /// `except ValueError` catches it.
    pub fn is_value_error(&self) -> bool {
        matches!(
            self.kind,
            Kind::ValueError
                | Kind::ParserError
                | Kind::DateutilParserError
                | Kind::InvalidTimezone
                | Kind::NonExistingTime
                | Kind::AmbiguousTime
                | Kind::UnicodeDecodeError
        )
    }

    /// `except pendulum.parsing.exceptions.ParserError` catches it.
    pub fn is_pendulum_parser_error(&self) -> bool {
        self.kind == Kind::ParserError
    }

    /// `except KeyError` catches it.
    pub fn is_key_error(&self) -> bool {
        matches!(self.kind, Kind::KeyError | Kind::ZoneInfoNotFoundError)
    }
}

/// `str(exception)`: the message, as [`eos_numeric::PyException`] asks.
impl fmt::Display for PyError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.message)
    }
}

impl std::error::Error for PyError {}

impl eos_numeric::PyException for PyError {
    fn class_name(&self) -> &'static str {
        self.kind.name()
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        self.cause
            .as_deref()
            .map(|cause| cause as &dyn eos_numeric::PyException)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_class_has_the_name_python_gives_it() {
        let names = [
            (Kind::ValueError, "ValueError"),
            (Kind::TypeError, "TypeError"),
            (Kind::OverflowError, "OverflowError"),
            (Kind::AttributeError, "AttributeError"),
            (Kind::KeyError, "KeyError"),
            (Kind::IndexError, "IndexError"),
            (Kind::RuntimeError, "RuntimeError"),
            (Kind::NotImplementedError, "NotImplementedError"),
            (Kind::ParserError, "ParserError"),
            (Kind::DateutilParserError, "ParserError"),
            (Kind::InvalidTimezone, "InvalidTimezone"),
            (Kind::NonExistingTime, "NonExistingTime"),
            (Kind::AmbiguousTime, "AmbiguousTime"),
            (Kind::ZoneInfoNotFoundError, "ZoneInfoNotFoundError"),
            (Kind::PendulumException, "PendulumException"),
            (Kind::StructError, "error"),
            (Kind::UnicodeDecodeError, "UnicodeDecodeError"),
            (Kind::AssertionError, "AssertionError"),
            (Kind::OsError, "OSError"),
            (Kind::FileNotFoundError, "FileNotFoundError"),
            (Kind::PermissionError, "PermissionError"),
            (Kind::IsADirectoryError, "IsADirectoryError"),
            (Kind::NotADirectoryError, "NotADirectoryError"),
            (Kind::FileExistsError, "FileExistsError"),
            (Kind::BlockingIOError, "BlockingIOError"),
            (Kind::ChildProcessError, "ChildProcessError"),
            (Kind::BrokenPipeError, "BrokenPipeError"),
            (Kind::ConnectionAbortedError, "ConnectionAbortedError"),
            (Kind::ConnectionRefusedError, "ConnectionRefusedError"),
            (Kind::ConnectionResetError, "ConnectionResetError"),
            (Kind::InterruptedError, "InterruptedError"),
            (Kind::ProcessLookupError, "ProcessLookupError"),
            (Kind::TimeoutError, "TimeoutError"),
            (Kind::InvalidOperation, "InvalidOperation"),
            (Kind::MemoryError, "MemoryError"),
            (Kind::PatternError, "PatternError"),
            (Kind::ZeroDivisionError, "ZeroDivisionError"),
            (Kind::DoesNotReturn, "DoesNotReturn"),
        ];
        for (kind, name) in names {
            assert_eq!(kind.name(), name, "{kind:?}");
        }
    }
}
