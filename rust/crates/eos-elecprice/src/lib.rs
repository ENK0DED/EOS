//! The electricity price prediction of EOS (`src/akkudoktoreos/prediction/elecprice*`),
//! ported to Rust.
//!
//! - [`calibration`]: `prediction/elecpricecalibration.py`, the versioned, causal
//!   calibration of the raw q10/q90 quantiles of the residual-load price model.
//! - [`pysort`]: `list.sort` of CPython 3.13, which `_quantile` needs for samples with NaN.
//!
//! The rules of the port and the golden cases that prove them are in `rust/PORTING.md`.

pub mod calibration;
pub mod error;
pub mod pysort;

pub use error::Error;
