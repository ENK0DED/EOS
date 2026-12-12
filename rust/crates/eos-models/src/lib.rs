//! Device models of the optimizer kernel.
//!
//! Port of the Python package `akkudoktoreos.devices.models`. One module per device type,
//! with the same names, parameters and arithmetic as the Python module, so that every
//! function gives the same bits as its original. Each function is replayed against golden
//! cases of the reference in `tests/`.
//!
//! - [`storage`]: house battery and electric vehicle (same type)
//! - [`inverter`]: hybrid inverter with efficiency curves and limits
//! - [`appliance`]: household appliance with a load profile from its start slot
//! - [`thermal`]: heat pump with a room model, planned like a battery
//! - [`error`]: the exceptions of the reference as an error type
//!
//! `jit.py`, the switch between numba and plain Python, has no counterpart: the compiled
//! behaviour is the reference.

pub mod appliance;
pub mod error;
pub mod inverter;
pub mod storage;
pub mod thermal;

pub use error::Error;
