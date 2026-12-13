//! Exceptions of the Python reference as an error type.

use std::fmt;

use eos_numeric::np::InterpError;
use eos_numeric::py::ZeroDivisionError;
use eos_numeric::{CreateError, PyException, unchecked};

/// A failure of a function of the reference.
///
/// The variants are the Python exceptions the reference raises, and `Display` writes the
/// message of the exception. [`Error::python_type`] names the exception class.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum Error {
    /// `ValueError` with its message.
    Value(String),
    /// `ZeroDivisionError` with the message of its operation: `division by zero` of
    /// compiled code ([`eos_numeric::njit::true_div`]), `float division by zero` of a
    /// division of Python floats ([`eos_numeric::py::true_div`]).
    ZeroDivision(ZeroDivisionError),
    /// `OverflowError` with its message.
    Overflow(String),
    /// `IndexError` with its message, of numpy or of a Python tuple.
    Index(String),
    /// `TypingError` of numba: a compiled function was called with an array of another
    /// number of dimensions than its code handles. The class and the moment (before an int
    /// is converted and before the function runs) are those of the reference, the text is
    /// not, by an explicit exemption: numba's message is the report of the failed
    /// compilation, with its internal signatures and the paths of its installation.
    Typing(String),
    /// Not an exception: an input for which the result of the reference does not follow
    /// from its source and its input. There are two kinds, and the text says which input
    /// and why:
    ///
    /// - compiled code reads or writes outside the memory of an array (it does not check an
    ///   index, see [`eos_numeric::unchecked`]), so the result is what other memory holds;
    /// - the result depends on the order of a Python set that holds a NaN, which follows
    ///   from the addresses of the float objects.
    ///
    /// One more input is reported so, as it is the same in kind: an array of more than
    /// 2^35 bytes ([`eos_numeric::MEMORY_BOUND`]), which Python gets or not depending on
    /// the memory of its machine (`MemoryError`, or the end of the process), and an array
    /// this machine does not reserve, which can be at or below that bound. That is an
    /// array whose size comes from an argument (a number of slots, of appliance cycles, of
    /// storages), the charge levels of
    /// [`levels_with_steps`](crate::storage::levels_with_steps), and an array compiled
    /// code makes from the shape of an array it was given (the results of a batch, an
    /// interpolated curve value). The sizes numpy and numba refuse themselves are not
    /// among them: those are their `ValueError`, for arrays Python can pass (numpy's
    /// rule) and for arrays made inside compiled code (numba's rule, which also makes
    /// arrays without elements that numpy has none of).
    Undefined(String),
}

impl Error {
    /// Returns the name of the Python exception class, `None` for [`Error::Undefined`].
    #[must_use]
    pub fn python_type(&self) -> Option<&'static str> {
        match self {
            Self::Value(_) => Some("ValueError"),
            Self::ZeroDivision(_) => Some(ZeroDivisionError::NAME),
            Self::Overflow(_) => Some("OverflowError"),
            Self::Index(_) => Some("IndexError"),
            Self::Typing(_) => Some("TypingError"),
            Self::Undefined(_) => None,
        }
    }

    /// Returns a `ValueError` with the given message.
    pub(crate) fn value(message: impl Into<String>) -> Self {
        Self::Value(message.into())
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Value(message)
            | Self::Overflow(message)
            | Self::Index(message)
            | Self::Typing(message)
            | Self::Undefined(message) => f.write_str(message),
            Self::ZeroDivision(error) => error.fmt(f),
        }
    }
}

impl std::error::Error for Error {}

impl PyException for Error {
    /// Returns the class of the Python exception. An [`Error::Undefined`] is no exception
    /// of the reference: its name here equals no recorded class.
    fn class_name(&self) -> &'static str {
        self.python_type().unwrap_or("Undefined")
    }
}

impl From<ZeroDivisionError> for Error {
    fn from(error: ZeroDivisionError) -> Self {
        Self::ZeroDivision(error)
    }
}

impl From<unchecked::Error> for Error {
    fn from(error: unchecked::Error) -> Self {
        match error {
            unchecked::Error::Outside { .. } => Self::Undefined(error.to_string()),
            unchecked::Error::Dimensions { .. } => Self::Typing(error.to_string()),
        }
    }
}

impl From<CreateError> for Error {
    fn from(error: CreateError) -> Self {
        match error {
            CreateError::Rank { .. }
            | CreateError::Dimension
            | CreateError::Negative
            | CreateError::TooBig => Self::Value(error.to_string()),
            CreateError::Memory { .. } => Self::Undefined(error.to_string()),
        }
    }
}

/// Returns the one element of a part `a[i, j]` that compiled code compares in the
/// condition of an `if`.
///
/// Of an array with exactly the dimensions the code has positions for, the part is one
/// number. Of one with more it is an array: numba compiles the comparison of an array and
/// takes its truth value (measured on numba 0.68.1), which is the comparison of its
/// element if it has one.
///
/// # Errors
///
/// The `ValueError` of numpy for the truth value of an array without elements or with
/// several.
pub fn truth_element<T: Copy>(part: &[T]) -> Result<T, Error> {
    match part {
        [value] => Ok(*value),
        [] => Err(Error::Value(
            "The truth value of an empty array is ambiguous. Use `array.size > 0` to check \
             that an array is not empty."
                .to_owned(),
        )),
        _ => Err(Error::Value(
            "The truth value of an array with more than one element is ambiguous. Use a.any() \
             or a.all()"
                .to_owned(),
        )),
    }
}

impl From<InterpError> for Error {
    fn from(error: InterpError) -> Self {
        Self::Value(error.to_string())
    }
}

/// Checks the int arguments of a compiled function: each must fit the signed 64 bit int
/// the function is compiled for.
///
/// A compiled function of the reference takes a Python int as `int64`. For a larger one
/// the call fails before the function runs.
///
/// A port calls this after it has checked the dimensions of its arrays, which is the
/// order of numba: a call with arrays of other dimensions than every call before finds no
/// compiled function, numba compiles one for the types of these arguments, and that
/// fails (`TypingError`) before any argument is converted. Measured on numba 0.68.1 with
/// `storage.py:table_entry` and `thermal.py:base_electric_w`: an array of a wrong number
/// of dimensions and an int of 2^63 raise `TypingError`.
///
/// # Errors
///
/// `OverflowError` ("int too big to convert") for a value above `i64::MAX`. That is what
/// the reference raises once the function is compiled for signed ints and arrays of these
/// dimensions, which every regular call before has done. The comparison with the
/// reference is with this signed specialisation. A first call of a process with such a
/// value compiles the function for an unsigned int instead (`uint64`), with other
/// arithmetic: measured, `table_entry` of a `(1, 1, 1)` array of ones with the storage
/// 2^63 then returns 1.0 and `base_electric_w` with the slot 2^63 and no heat returns
/// 0.0, where the signed specialisation raises.
pub fn compiled_ints(values: &[usize]) -> Result<(), Error> {
    if values.iter().all(|&value| i64::try_from(value).is_ok()) {
        Ok(())
    } else {
        Err(Error::Overflow("int too big to convert".to_owned()))
    }
}

/// Returns an int argument that [`compiled_ints`] accepted as the signed int compiled
/// code calculates with.
///
/// # Panics
///
/// If the value is above `i64::MAX`.
#[must_use]
pub fn signed(value: usize) -> i64 {
    i64::try_from(value).expect("checked by compiled_ints")
}

/// Returns an index of a numpy array as Python code of the reference reads it: checked.
///
/// - `index`: the index, not negative.
/// - `length`: the length of the axis.
/// - `axis`: the number of the axis in the message.
///
/// # Errors
///
/// What numpy raises for an index outside the axis: `IndexError` ("index 3 is out of bounds
/// for axis 0 with size 1"), and `OverflowError` for an int beyond 64 bits.
pub fn numpy_index(index: usize, length: usize, axis: usize) -> Result<usize, Error> {
    if index < length {
        Ok(index)
    } else if i64::try_from(index).is_err() {
        Err(Error::Overflow(
            "Python int too large to convert to C long".to_owned(),
        ))
    } else {
        Err(Error::Index(format!(
            "index {index} is out of bounds for axis {axis} with size {length}"
        )))
    }
}
