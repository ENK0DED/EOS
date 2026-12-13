//! Home Assistant and Node-RED integrations of `akkudoktoreos/adapter`.
//!
//! The worker owns one [Adapter]. Install its [Adapter::runtime] in the provider
//! settings and [Adapter::ems_runtime] in the common settings before constructing
//! the configuration. The caller supplies the transport and supervisor token.

mod adapter;
mod adapterabc;
mod homeassistant;
mod nodered;

pub use adapter::{Adapter, ProviderIds};
pub use adapterabc::{Provider, Stage};
pub use eos_data::{DataError as Error, Result};
pub use homeassistant::{CORE_API, HomeAssistant, convert_entity_state};
