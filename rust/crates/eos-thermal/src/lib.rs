//! The thermal models of EOS, ported from `src/akkudoktoreos/thermal/`.
//! Includes distribution dynamics, state estimation, diagnostics, absence storage,
//! comfort bands, tracking, settings and the optimizer device builder. The presence
//! models and forecasts use the measurement quality of `measurement/quality.py`.

pub mod error;
mod fields;
pub mod number;
pub mod planninginput;
pub mod presence;
pub mod presencehistory;
pub mod pyjson;
mod pyops;
pub mod quality;
mod solve;
pub mod thermalabsences;
pub mod thermalcomfort;
pub mod thermaldiagnostics;
pub mod thermaldistribution;
pub mod thermaldistributionlearning;
pub mod thermallearning;
pub mod thermalmodels;
pub mod thermalsettings;
pub mod thermaltracking;

pub use error::{Error, Result};
pub use number::{Number, saturating_i64};
