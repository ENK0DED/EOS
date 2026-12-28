//! Home Assistant, Node-RED and MQTT integrations of `akkudoktoreos/adapter`.
//!
//! The worker owns one [Adapter]. Install its [Adapter::runtime] in the provider
//! settings and [Adapter::ems_runtime] in the common settings before constructing
//! the configuration. The caller supplies the transport, the supervisor token and the
//! connector of MQTT.

mod access;
mod adapter;
mod adapterabc;
mod diagnostics;
mod dispatch;
mod homeassistant;
mod mqtt;
mod nodered;

pub use access::{CORE_API, adapter_access};
pub use adapter::{Adapter, ProviderIds};
pub use adapterabc::{CANCELLED_ERROR, Progress, Provider, Stage, Stop};
pub use diagnostics::{Diagnostic, Kind};
pub use dispatch::{active_instruction_states, active_solution_values, instruction_payload};
pub use eos_data::{DataError as Error, Result};
pub use homeassistant::{
    HomeAssistant, convert_entity_state, convert_to_expected_unit, expected_unit,
};
pub use mqtt::{Log, Severity, discovery_node_id};
