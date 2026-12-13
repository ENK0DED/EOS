//! `pickle.dumps` and `pickle.loads` of CPython 3.13 for the values that EOS stores in a
//! database: record dumps (`record.model_dump()`, protocol 5) and the metadata dict
//! (the default protocol 4).
//!
//! The project has no other pickle writer, and the reader of `eos-scipy` is private to
//! that crate and knows only the pickle of a grid interpolator: both live here.

pub mod convert;
mod reader;
mod value;
mod writer;

use std::fmt;

pub use reader::{MAX_RECORD_FIELDS, loads, loads_record};
pub use value::{
    DateTimeForm, DateTimeObj, DeltaObj, Dict, DtypeObj, EnumObj, Global, List, MethodObj, PyInt,
    PyStr, Tuple, Value, ZoneObj,
};
pub use writer::{MAX_DEPTH, dumps};

/// `pickle.HIGHEST_PROTOCOL` (records).
pub const HIGHEST_PROTOCOL: u8 = 5;
/// `pickle.DEFAULT_PROTOCOL` (metadata).
pub const DEFAULT_PROTOCOL: u8 = 4;

/// An exception of `pickle.dumps` or `pickle.loads`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum PickleError {
    /// An exception of the unpickler or of a constructor it calls: class and message.
    Raised {
        /// The class of the exception (`UnpicklingError`, `EOFError`, ...).
        class_name: &'static str,
        /// `str(exception)`.
        message: String,
    },
    /// An exception of a constructor that `eos-time` raises.
    Python(eos_time::error::PyError),
    /// A value, opcode or global the port does not handle; Python goes on or raises
    /// what the port cannot know (a `NotImplementedError` of the port).
    Unsupported(String),
}

impl From<eos_time::error::PyError> for PickleError {
    fn from(error: eos_time::error::PyError) -> Self {
        Self::Python(error)
    }
}

impl fmt::Display for PickleError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Raised { message, .. } => f.write_str(message),
            Self::Python(error) => write!(f, "{error}"),
            Self::Unsupported(what) => write!(f, "Not ported: {what}"),
        }
    }
}

impl std::error::Error for PickleError {}

impl eos_numeric::PyException for PickleError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Raised { class_name, .. } => class_name,
            Self::Python(error) => eos_numeric::PyException::class_name(error),
            Self::Unsupported(_) => "NotImplementedError",
        }
    }

    fn cause(&self) -> Option<&dyn eos_numeric::PyException> {
        match self {
            Self::Python(error) => eos_numeric::PyException::cause(error),
            _ => None,
        }
    }
}
