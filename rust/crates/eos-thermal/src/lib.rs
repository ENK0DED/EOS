//! The thermal model of EOS, ported from `src/akkudoktoreos/thermal/` with exact parity:
//! the declared models, the hydraulic distribution, the causal state estimate and fit,
//! the emitter estimate and the diagnostics, and the measurement sample quality of
//! `measurement/quality.py`.

pub mod error;
mod fields;
pub mod number;
pub mod quality;
pub mod thermaldiagnostics;
pub mod thermaldistribution;
pub mod thermaldistributionlearning;
pub mod thermallearning;
pub mod thermalmodels;

pub use error::{Error, Result};
pub use number::{Number, saturating_i64};
