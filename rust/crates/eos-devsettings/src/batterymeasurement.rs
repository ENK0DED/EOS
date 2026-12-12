//! `devices/settings/batterymeasurement.py`: the battery operating point from the
//! measurements.

use crate::batteryresolution::{
    BATTERY_DEFAULT_SOC_FACTOR, BATTERY_DEFAULT_TEMPERATURE_DEGC, BatteryOperatingPoint,
};
use crate::devicemeasurement::{DEVICE_MEASUREMENT_MAX_AGE, MeasurementSource, get_measured_value};

/// `BATTERY_MEASUREMENT_MAX_AGE`.
pub const BATTERY_MEASUREMENT_MAX_AGE: &str = DEVICE_MEASUREMENT_MAX_AGE;

/// `_soc_factor_or_default`: a measured SoC factor clamped to \[0, 1\], else the default.
#[must_use]
pub fn soc_factor_or_default(value: Option<f64>) -> f64 {
    match value {
        Some(value) if value.is_finite() => {
            eos_numeric::py::min(eos_numeric::py::max(value, 0.0), 1.0)
        }
        _ => BATTERY_DEFAULT_SOC_FACTOR,
    }
}

/// `_temperature_or_default`: a measured temperature \[degC\], else the default.
#[must_use]
pub fn temperature_or_default(value: Option<f64>) -> f64 {
    match value {
        Some(value) if value.is_finite() => value,
        _ => BATTERY_DEFAULT_TEMPERATURE_DEGC,
    }
}

/// `_power_magnitude_or_none`: a measured power as positive magnitude \[W\], `None` for a
/// missing, non-finite or zero measurement.
#[must_use]
pub fn power_magnitude_or_none(value: Option<f64>) -> Option<f64> {
    match value {
        Some(value) if value.is_finite() && value != 0.0 => Some(value.abs()),
        _ => None,
    }
}

/// The measurement keys `measure_operating_point` reads, from the computed fields of the
/// battery settings.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct BatteryMeasurementKeys {
    /// `measurement_key_temperature_degc`.
    pub temperature_degc: String,
    /// `measurement_key_soc_factor`.
    pub soc_factor: String,
    /// `measurement_key_charge_power_w`.
    pub charge_power_w: String,
    /// `measurement_key_discharge_power_w`.
    pub discharge_power_w: String,
}

impl BatteryMeasurementKeys {
    /// The keys of a battery device id.
    #[must_use]
    pub fn of_device(device_id: &str) -> Self {
        Self {
            temperature_degc: format!("{device_id}-temperature-degc"),
            soc_factor: format!("{device_id}-soc-factor"),
            charge_power_w: format!("{device_id}-charge-power-w"),
            discharge_power_w: format!("{device_id}-discharge-power-w"),
        }
    }
}

/// `measure_operating_point(settings, target_datetime)`: the operating point from the
/// measurements, in the order temperature, SoC, charge power, discharge power. Never fails:
/// missing measurements fall back to the reference operating point. The warnings of failed
/// queries are appended to `warnings`.
pub fn measure_operating_point(
    keys: &BatteryMeasurementKeys,
    source: &dyn MeasurementSource,
    warnings: &mut Vec<String>,
) -> BatteryOperatingPoint {
    let temperature = get_measured_value(source, &keys.temperature_degc, warnings);
    let soc_factor = get_measured_value(source, &keys.soc_factor, warnings);
    let charge_power = get_measured_value(source, &keys.charge_power_w, warnings);
    let discharge_power = get_measured_value(source, &keys.discharge_power_w, warnings);
    BatteryOperatingPoint {
        temperature_degc: temperature_or_default(temperature),
        soc_factor: soc_factor_or_default(soc_factor),
        charge_power_w: power_magnitude_or_none(charge_power),
        discharge_power_w: power_magnitude_or_none(discharge_power),
    }
}
