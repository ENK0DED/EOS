//! `akkudoktoreos/utils/gridinterpolator.py`: the port of eos-scipy
//! ([`eos_scipy::gridinterpolator`]) and the two pieces it leaves to the caller.
//!
//! - [`configured_grid_interpolator_backend`]: the backend the setting
//!   `optimization.self_consumption_interpolator` names, given as data
//!   ([`ConfiguredBackend`]); any failure is `SCIPY`.
//! - [`load_grid_interpolator_path`]: `load_grid_interpolator(path)` of a path, with the
//!   `OSError` of `open(path, "rb")`; eos-scipy reads the bytes of the pickle.
//!
//! The pickle reader is eos-scipy's (see its module `pickle`): the binary opcodes of the
//! protocols 1 to 5 apart from `READONLY_BUFFER` (0x98), and of the text opcodes only
//! `GLOBAL` and `PERSID`. Protocol 1 writes some values with text opcodes (a bool as
//! `INT`, `I01\n`; an int beyond 32 bits as `LONG`), so such a pickle is refused with
//! `NotImplementedError` ("Not ported: the pickle opcode 0x49. ..."), where Python goes
//! on (for `I01\n.`, to the `UnpicklingError` "File does not hold a
//! RegularGridInterpolator.").
//! A path is read with `load_grid_interpolator_file`, as Python reads a file opened by
//! its path; where a malformed pickle crosses the end of a frame Python's outcome depends
//! on the size of the buffer of the file, and the port refuses it with
//! `NotImplementedError`. The bundled table
//! `src/akkudoktoreos/data/regular_grid_interpolator.pkl` (protocol 4) has no such frame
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
