//! Exceptions of the Python reference as an error type.

use std::fmt;

use eos_numeric::py::ZeroDivisionError;
use eos_numeric::{CreateError, PyException, unchecked};

/// A failure of a function of the reference.
///
/// The exceptions of the models, the kernel and the objective ([`eos_objective::Error`],
/// which holds [`eos_models::Error`]), the `RuntimeError` of `checks.py:check_plan` and the
/// `RecursionError` of `appliances.py:joint_rows` and the `TypeError` of numpy arrays of
/// more dimensions in `heatplan.py:plan_heat`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// An exception of the models, the kernel or the objective, or
    /// [`eos_models::Error::Undefined`].
    Objective(eos_objective::Error),
    /// `RuntimeError` with its message.
    Runtime(String),
    /// `RecursionError` with its message.
    Recursion(String),
    /// `TypeError` with its message.
    Type(String),
}

impl Error {
    /// Returns the name of the Python exception class, `None` for
    /// [`eos_models::Error::Undefined`].
    #[must_use]
    pub fn python_type(&self) -> Option<&'static str> {
        match self {
            Self::Objective(error) => error.python_type(),
            Self::Runtime(_) => Some("RuntimeError"),
            Self::Recursion(_) => Some("RecursionError"),
            Self::Type(_) => Some("TypeError"),
        }
    }

    /// Returns a `ValueError` with the given message.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        eos_models::Error::Value(message.into()).into()
    }

    /// Returns an `IndexError` with the given message.
    pub(crate) fn index(message: impl Into<String>) -> Self {
        eos_models::Error::Index(message.into()).into()
    }

    /// Returns the `IndexError` of a Python tuple: "tuple index out of range".
    pub(crate) fn tuple_index() -> Self {
        Self::index("tuple index out of range")
    }

    /// Returns the `IndexError` of a Python int from 2^63 on as an index of a tuple or a
    /// list: it does not fit `Py_ssize_t`, which is checked before the range.
    pub(crate) fn index_size() -> Self {
        Self::index("cannot fit 'int' into an index-sized integer")
    }

    /// Returns the `OverflowError` of a Python int from 2^63 on as an index of a numpy
    /// array: "Python int too large to convert to C long", checked before the rank and the
    /// range (measured on numpy 2.4.6).
    pub(crate) fn numpy_index_size() -> Self {
        eos_models::Error::Overflow("Python int too large to convert to C long".to_owned()).into()
    }

    /// Returns numpy's `IndexError` for a non-negative index outside an axis, or
    /// [`Error::numpy_index_size`] for one from 2^63 on.
    pub(crate) fn numpy_position(index: usize, axis: usize, size: usize) -> Self {
        i64::try_from(index).map_or_else(
            |_| Self::numpy_index_size(),
            |index| Self::numpy_index(index, axis, size),
        )
    }

    /// Returns numpy's `IndexError` for an index outside an axis of an array.
    pub(crate) fn numpy_index(index: i64, axis: usize, size: usize) -> Self {
        Self::index(format!(
            "index {index} is out of bounds for axis {axis} with size {size}"
        ))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Objective(error) => error.fmt(f),
            Self::Runtime(message) | Self::Recursion(message) | Self::Type(message) => {
                f.write_str(message)
            }
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    /// Returns the class of the Python exception. An undefined result is no exception of
    /// the reference: its name here equals no recorded class.
    fn class_name(&self) -> &'static str {
        self.python_type().unwrap_or("Undefined")
    }
}

impl From<eos_objective::Error> for Error {
    fn from(error: eos_objective::Error) -> Self {
        Self::Objective(error)
    }
}

impl From<eos_models::Error> for Error {
    fn from(error: eos_models::Error) -> Self {
        Self::Objective(error.into())
    }
}

impl From<ZeroDivisionError> for Error {
    fn from(error: ZeroDivisionError) -> Self {
        eos_models::Error::from(error).into()
    }
}

impl From<unchecked::Error> for Error {
    fn from(error: unchecked::Error) -> Self {
        eos_models::Error::from(error).into()
    }
}

impl From<CreateError> for Error {
    fn from(error: CreateError) -> Self {
        eos_models::Error::from(error).into()
    }
}

/// Returns an element of a Python tuple, or its `IndexError` (also for an index from
/// 2^63 on, [`Error::index_size`]).
pub(crate) fn tuple_item<T>(items: &[T], index: usize) -> Result<&T, Error> {
    if i64::try_from(index).is_err() {
        return Err(Error::index_size());
    }
    items.get(index).ok_or_else(Error::tuple_index)
}
