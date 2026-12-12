//! The home appliances of the planner: which orders (cycles of a local day) runs may have
//! served and which an appliance may still run.
//!
//! Port of the Python modules of `akkudoktoreos.devices`, one module per Python module,
//! with the same names, parameters and arithmetic. Each function is replayed against
//! golden cases of the reference in `tests/`.
//!
//! - [`appliancemasks`]: [`OrderMasks`](appliancemasks::OrderMasks), the masks of the
//!   orders a run may have served, from the time windows of the appliance
//! - [`appliancehistory`]: the orders still open given the reported runs
//!   ([`safe_choices`](appliancehistory::safe_choices),
//!   [`OpenOrders`](appliancehistory::OpenOrders)), the ends of reported runs and the
//!   count of completed cycles of a day
//! - [`appliancescheduling`]: the allowed start slots of an appliance, the runs to plan
//!   ([`plan_appliance`](appliancescheduling::plan_appliance)) and the expected load of
//!   the daily appliances beyond the horizon; the settings come in through
//!   [`ApplianceSettings`](appliancescheduling::ApplianceSettings)
//!
//! The failures of functions on date-times and time windows are [`eos_timewindow::Error`]
//! (and [`appliancescheduling::Error`] in the scheduling), the others
//! [`eos_time::error::PyError`]: the exceptions of the reference, with the
//! message of the Python exception as `Display`.

pub mod appliancehistory;
pub mod appliancemasks;
pub mod appliancescheduling;
pub mod pynum;

/// A result of the functions on date-times and time windows.
pub type Result<T> = std::result::Result<T, eos_timewindow::Error>;
