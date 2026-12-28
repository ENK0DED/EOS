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
//! - `pyops` (private): the Python operations on lists of floats the module uses (`sorted`,
//!   `bisect_left`, `max`, `set`).

pub mod catalog;
pub mod classes;
pub mod functions;
pub mod models;
mod pyops;

pub use catalog::{
    CatalogFiles, PackageFolder, get_heat_pump_preset, list_heat_pump_presets, read_catalog,
};
pub use functions::{
    WeatherAttributes, WeatherRecord, calculate_dew_point, describe_rated_temperatures,
    evaluate_heat_pump, evaluate_heat_pump_electricity, evaluate_water_heating_curve,
    frost_defrost_rate_per_hour, frost_energy_per_defrost_kwh, frost_physics_skip_flag,
    get_heat_pump_operating_points, infer_thermal_power_from_electric, outside_operating_range,
};

pub use models::{
    FromInstance, HeatPumpCapacityPoint, HeatPumpCopPoint, HeatPumpDefrostSettings,
    HeatPumpElectricalBreakdown, HeatPumpElectricalSettings, HeatPumpOperatingPoint,
    HeatPumpPerformance, HeatPumpProfile, HeatPumpProvenance, HeatPumpThermalEstimate, Validated,
    WaterHeatingCurve, WaterHeatingCurveResult,
};
