//! `akkudoktoreos/utils/gridinterpolator.py`: the port of eos-scipy
//! ([`eos_scipy::gridinterpolator`]) and the two pieces it leaves to the caller.
//!
//! - [`configured_grid_interpolator_backend`]: the backend the setting
//!   `optimization.self_consumption_interpolator` names, given as data
//!   ([`ConfiguredBackend`]); any failure is `SCIPY`.
//! - [`load_grid_interpolator_path`]: `load_grid_interpolator(path)` of a path, with the
//!   `OSError` of `open(path, "rb")`; eos-scipy reads the bytes of the pickle.
//!
//! The pickle reader is eos-scipy's: the opcodes of the binary protocols 1 to 5, and of
//! the text protocol only `GLOBAL` and `PERSID` (see the module `pickle` of eos-scipy).
//! Python reads a file opened by its path with prefetching, eos-scipy reads like Python
//! reading `io.BytesIO`; the two differ only for a malformed pickle whose argument crosses
//! the end of a frame. The bundled table `src/akkudoktoreos/data/regular_grid_interpolator.pkl`
//! (protocol 4) is read the same both ways (case
//! `core/gridinterpolator/configured_table_values`).

use std::fmt;

use eos_numeric::PyException;
use eos_time::error::PyError;

use crate::pathlib::{Fs, PyPath};

pub use eos_scipy::gridinterpolator::{
    GridInterpolatorBackend, GridInterpolatorError, LinearGridInterpolator,
    SwitchableGridInterpolator, load_grid_interpolator,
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

/// `load_grid_interpolator(path)` of a path.
///
/// # Errors
///
/// The `OSError` of `open(path, "rb")` and of reading (`FileNotFoundError`,
/// `IsADirectoryError`, `PermissionError`, with the path), and the exceptions of
/// [`load_grid_interpolator`].
pub fn load_grid_interpolator_path(
    fs: &Fs,
    path: &PyPath,
) -> Result<LinearGridInterpolator, LoadError> {
    let pickled = fs.read_bytes(path).map_err(LoadError::Os)?;
    load_grid_interpolator(&pickled).map_err(LoadError::Table)
}
