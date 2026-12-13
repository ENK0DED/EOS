//! `akkudoktoreos/devices/heatpump.py`: pure heat-pump performance maps, with explicit
//! support and provenance.
//!
//! - [`classes`][]: the pydantic models of the module, declared on `eos-pydantic` as the
//!   Python classes declare them (fields, constraints, descriptions, validators, config).
//! - [`models`][]: the typed structs the functions read, each read from an instance of its
//!   class ([`models::FromInstance`]), and [`models::Validated`], an instance the port built
//!   as the reference builds it.
//! - [`functions`][]: the functions of the module.
//! - [`catalog`][]: `_read_catalog`, `list_heat_pump_presets` and `get_heat_pump_preset`.
//! - [`pyops`][]: the Python operations on lists of floats the module uses (`sorted`,
//!   `bisect_left`, `max`, `set`).

pub mod classes;
pub mod models;

pub use models::{
    FromInstance, HeatPumpCapacityPoint, HeatPumpCopPoint, HeatPumpDefrostSettings,
    HeatPumpElectricalBreakdown, HeatPumpElectricalSettings, HeatPumpOperatingPoint,
    HeatPumpPerformance, HeatPumpProfile, HeatPumpProvenance, HeatPumpThermalEstimate, Validated,
    WaterHeatingCurve, WaterHeatingCurveResult,
};
