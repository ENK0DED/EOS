//! The scipy functions the Python reference calls, as scipy 1.17.1 computes them.
//!
//! One module per scipy module:
//!
//! - [`linalg`]: `scipy.linalg.expm`, the matrix exponential, and `scipy.linalg.svd`, both
//!   bit for bit (OpenBLAS in one thread).
//! - [`optimize`]: `scipy.optimize.least_squares` with the method `trf`, bounds and a
//!   Jacobian of forward differences, bit for bit.
//! - [`openblas`]: the BLAS routines and the LU decomposition behind them, with the bits of
//!   the Haswell kernels of OpenBLAS. The LAPACK routines of the singular value
//!   decomposition are in a private module.
//! - [`interpolate`]: `scipy.interpolate.RegularGridInterpolator` for linear interpolation
//!   on a grid of two dimensions, bit for bit.
//! - [`gridinterpolator`]: the module `akkudoktoreos.utils.gridinterpolator` of the
//!   reference, which evaluates such a grid with numpy or with scipy and reads it from a
//!   pickle.
//!
//! Golden cases: `parity/golden/scipy`, recorded by `parity/targets/scipypieces.py`.
//! `rust/PORTING.md` has the rules and what differs from scipy.

pub mod gridinterpolator;
pub mod interpolate;
mod lapack;
pub mod linalg;
pub mod openblas;
pub mod optimize;
mod pickle;
mod pyrepr;

/// An input for which scipy returns a result and this port does not: the error of the
/// public functions beyond a limit of the port. Not an exception of scipy.
///
/// The message names the limit, `Not ported: ... scipy computes there.`, and the class
/// name is `NotImplementedError`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct NotPorted {
    what: String,
}

impl NotPorted {
    /// Returns the error for what is not ported, e.g. `dgetrf of 33 columns, more than 32`.
    pub(crate) fn new(what: impl Into<String>) -> Self {
        Self { what: what.into() }
    }
}

impl std::fmt::Display for NotPorted {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        write!(f, "Not ported: {}. scipy computes there.", self.what)
    }
}

impl std::error::Error for NotPorted {}

impl eos_numeric::PyException for NotPorted {
    fn class_name(&self) -> &'static str {
        "NotImplementedError"
    }
}
