//! Device models of the optimizer kernel.
//!
//! Port of the Python package `akkudoktoreos.devices.models`. One module per device type,
//! with the same names, parameters and arithmetic as the Python module, so that every
//! function gives the same bits as its original. Each function is replayed against golden
//! cases of the reference in `tests/`.
//!
//! Ported so far:
//!
//! - [`inverter`]: hybrid inverter with efficiency curves and limits
//! - [`appliance`]: household appliance with a load profile from its start slot

pub mod appliance;
pub mod inverter;
