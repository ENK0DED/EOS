//! `akkudoktoreos/utils/gridinterpolator.py`: the port of eos-scipy
//! ([`eos_scipy::gridinterpolator`]) and the two pieces it leaves to the caller.
//!
//! - [`configured_grid_interpolator_backend`]: the backend the setting
//!   `optimization.self_consumption_interpolator` names, given as data
//!   ([`ConfiguredBackend`]); any failure is `SCIPY`.
//! - [`load_grid_interpolator_path`]: `load_grid_interpolator(path)` of a path, with the
//!   `OSError` of `open(path, "rb")`; eos-scipy reads the bytes of the pickle.
//!
//! The pickle reader is eos-scipy's (see its module `pickle`). It reads every opcode of
//! CPython 3.13 but these, which are a typed `NotImplementedError` ("Not ported: the
//! pickle opcode 0x..") where Python goes on:
//!
//! - `READONLY_BUFFER` (0x98) of protocol 5;
//! - `BINSTRING` (0x54), `SHORT_BINSTRING` (0x55) and `OBJ` (0x6f) of protocol 1
//!   (`U\x01x.`: Python's `UnpicklingError` "File does not hold a
//!   RegularGridInterpolator.");
//! - of protocol 0, the opcodes with a text argument or an older form apart from `GLOBAL`
//!   and `PERSID`: `FLOAT`, `INT`, `LONG`, `STRING`, `UNICODE`, `DICT`, `GET`, `INST`,
//!   `LIST` and `PUT`. Protocol 1 writes a bool as `INT` (`I01\n`) and an int beyond 32
//!   bits as `LONG`, so such a pickle is refused too.
//!
//! A path is read with `load_grid_interpolator_file`, as Python reads a file opened by
//! its path. It refuses where Python's outcome may differ, by two rules of the requested
//! count against the bytes available: an argument or a line that the buffer holds only
//! in part (a frame that ends before it, in a malformed pickle; Python's outcome then
//! depends on the size of the file's buffer), and a count of at least 131072 bytes, of
//! an argument or a bytes object, that is more than the file still holds (Python
//! allocates it first). The bundled table
//! `src/akkudoktoreos/data/regular_grid_interpolator.pkl` (protocol 4) meets neither
//! (cases `core/gridinterpolator/configured_table_values`,
//! `core/gridinterpolator/load_grid_interpolator_tree` "bundled table").

use std::fmt;

use eos_numeric::PyException;
use eos_time::error::PyError;

use crate::pathlib::{Fs, PyPath};

pub use eos_scipy::gridinterpolator::{
    GridInterpolatorBackend, GridInterpolatorError, LinearGridInterpolator,
    SwitchableGridInterpolator, load_grid_interpolator, load_grid_interpolator_file,
};

/// What `get_config().optimization.self_consumption_interpolator` gives.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ConfiguredBackend<'a> {
    /// A str, or a member of `GridInterpolatorBackend` (its value).
    Text(&'a str),
    /// A value of another type (`None`, an int, a float).
    Other,
    /// `get_config()` or the attribute lookup raised.
    Unavailable,
}

/// `configured_grid_interpolator_backend()`: `GridInterpolatorBackend(setting)`, and
/// `SCIPY` for every exception (any other text, also `NUMPY` or `numpy ` with a space,
/// another type, no configuration).
pub fn configured_grid_interpolator_backend(
    setting: ConfiguredBackend<'_>,
) -> GridInterpolatorBackend {
    match setting {
        ConfiguredBackend::Text(text) => text.parse().unwrap_or(GridInterpolatorBackend::Scipy),
        ConfiguredBackend::Other | ConfiguredBackend::Unavailable => GridInterpolatorBackend::Scipy,
    }
}

/// An exception of [`load_grid_interpolator_path`].
#[derive(Debug, Clone, PartialEq)]
pub enum LoadError {
    /// The `OSError` of opening or reading the file.
    Os(PyError),
    /// An exception of reading the table (see [`load_grid_interpolator`]).
    Table(GridInterpolatorError),
}

impl fmt::Display for LoadError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Os(error) => f.write_str(&error.message),
            Self::Table(error) => fmt::Display::fmt(error, f),
        }
    }
}

impl PyException for LoadError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::Os(error) => error.kind.name(),
            Self::Table(error) => error.class_name(),
        }
    }
}

/// `load_grid_interpolator(path)` of a `Path` (its normalized text).
///
/// # Errors
///
/// The `OSError` of `open(path, "rb")` and of reading (`FileNotFoundError`,
/// `IsADirectoryError`, `PermissionError`, with the path), and the exceptions of
/// [`load_grid_interpolator_file`], the reader of a file (not of a `BytesIO`): a malformed
/// pickle whose outcome in Python depends on the buffer of the file is refused with
/// `NotImplementedError`.
pub fn load_grid_interpolator_path(
    fs: &Fs,
    path: &PyPath,
) -> Result<LinearGridInterpolator, LoadError> {
    let pickled = fs.read_bytes(path).map_err(LoadError::Os)?;
    load_grid_interpolator_file(&pickled).map_err(LoadError::Table)
}

/// `load_grid_interpolator(source)` of a str (`os.fsencode(source)`), which `open` takes
/// as it is: `"tables/1/"` is a folder (`NotADirectoryError` for a file), `"./a//b"` keeps
/// its slashes in the message, `""` is no file (`FileNotFoundError`, where `Path("")` is
/// `.`).
///
/// # Errors
///
/// As [`load_grid_interpolator_path`], with the name as given.
pub fn load_grid_interpolator_str(
    fs: &Fs,
    source: &[u8],
) -> Result<LinearGridInterpolator, LoadError> {
    let pickled = fs.read_file(source).map_err(LoadError::Os)?;
    load_grid_interpolator_file(&pickled).map_err(LoadError::Table)
}
