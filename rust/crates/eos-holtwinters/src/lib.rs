//! Holt-Winters fallback of the price predictions.
//!
//! Port of `PricePredictionProviderBase._predict_ets` (`akkudoktoreos/prediction/
//! priceabc.py`) and of everything it reaches in statsmodels 0.15.0, pandas 3.1.1,
//! scipy 1.17.1 and OpenBLAS, so that a forecast has the same bits as in the reference.
//! One module per source file, from the reference down:
//!
//! - [`priceabc`]: `_cap_outliers` and `_predict_ets`
//! - [`model`]: statsmodels' `ExponentialSmoothing` (additive seasonal component, no
//!   trend): start values, fit, forecast
//! - [`initialization`]: statsmodels' initial level and seasonal values
//! - [`rolling`]: the rolling mean of pandas the initialization uses
//! - [`smoothers`]: the objective, statsmodels' compiled smoother
//! - [`minimize`]: scipy's driver of L-BFGS-B
//! - [`numdiff`]: scipy's finite-difference gradient
//! - [`lbfgsb`]: scipy's L-BFGS-B
//! - [`openblas`]: the BLAS and LAPACK routines with the bits of the Haswell kernels
//!
//! Every function is replayed against golden cases of the reference in `tests/`.

pub mod error;
pub mod initialization;
pub mod lbfgsb;
pub mod minimize;
pub mod model;
pub mod numdiff;
pub mod openblas;
pub mod priceabc;
pub mod rolling;
pub mod smoothers;
mod x87;

pub use error::ValueError;
