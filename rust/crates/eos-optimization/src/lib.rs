//! From the configuration and the forecasts to a plan: the planning request, the planner
//! and the solution of the device by device optimizer.
//!
//! Port of the Python modules `akkudoktoreos/optimization/request/` (`grid.py`,
//! `request.py`, `devices.py`, `thermal.py`, `task.py`), `optimization/planner.py`,
//! `optimization/solution.py`, `optimization/forecast.py`, the solution model of
//! `optimization/optimization.py` and `devices/devices.py`, `devices/devicesabc.py`, one
//! module per Python module. Where the reference reads the configuration, the prediction
//! or the measurements through a singleton, the functions take plain inputs; the clock is
//! an input. `rust/PORTING.md` (section `eos-optimization`) lists what is ported and what
//! differs.

pub mod appliances;
pub mod devices;
pub mod devicesabc;
pub mod error;
pub mod forecast;
pub mod grid;
pub mod live;
pub mod live_thermal;
pub mod planner;
pub mod pyops;
pub mod request;
pub mod requestdevices;
pub mod requestmodel;
pub mod solution;
pub mod solutionmodel;
pub mod task;
pub mod thermal;
pub mod workload;

pub use error::{Error, Result};
