//! Device by device search for the energy plan.
//!
//! Port of the Python package `akkudoktoreos/optimization/search/`: the search improves a
//! plan device by device (dynamic programming over the state of charge of one storage
//! against the rest of the house), then pairs of storages, and accepts a move only if the
//! exact objective falls. `rust/PORTING.md`, section "The search (`eos-search`)", lists
//! the rules of the port.

pub mod actions;
pub mod appliances;
mod broadcast;
pub mod checks;
pub mod dpkernel;
pub mod error;
pub mod heatplan;
pub mod moves;
pub mod pysort;
pub mod search;
pub mod settings;
pub mod warmstart;

pub use checks::{Violation, check_plan, repair_plan};
pub use error::Error;
pub use search::{DeviceRef, DeviceSearch, SearchResult, SearchStats};
pub use settings::{ApplianceSchedule, SearchSettings, SearchSpace};
pub use warmstart::{empty_plan, shift_plan};
