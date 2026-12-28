//! The settings models of `akkudoktoreos/adapter/`, one module per Python module.

#[allow(
    clippy::module_inception,
    reason = "named after the Python module `adapter/adapter.py`"
)]
pub mod adapter;
pub mod homeassistant;
pub mod mqtt;
pub mod nodered;
