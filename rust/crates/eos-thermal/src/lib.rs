//! The thermal model of EOS, ported from `src/akkudoktoreos/thermal/` with exact parity:
//! the declared models, the hydraulic distribution, the causal state estimate and fit,
//! the emitter estimate and the diagnostics, the reported absences, the comfort bands, the tracking pilot, the thermal settings, the measurement sample
//! quality of `measurement/quality.py` and the presence models of `prediction/presence.py`
//! that thermal planning reads.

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
