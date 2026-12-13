//! The settings models of `akkudoktoreos/measurement/`, one module per Python module.

pub mod batterycapacity;
pub mod household;
#[allow(
    clippy::module_inception,
    reason = "named after the Python module `measurement/measurement.py`"
)]
pub mod measurement;
