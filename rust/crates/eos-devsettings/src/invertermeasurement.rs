//! `devices/settings/invertermeasurement.py`: the inverter operating point (ambient
//! temperature) from the measurements.

use crate::devicemeasurement::{MeasurementSource, get_measured_value};
use crate::inverterresolution::{INVERTER_DEFAULT_TEMPERATURE_DEGC, InverterOperatingPoint};

/// `_temperature_or_default`: a measured ambient temperature \[degC\], else 45 degC.
#[must_use]
pub fn temperature_or_default(value: Option<f64>) -> f64 {
    match value {
        Some(value) if value.is_finite() => value,
        _ => INVERTER_DEFAULT_TEMPERATURE_DEGC,
    }
}

/// `measure_operating_point(settings, target_datetime)`: the ambient temperature of the
/// measurement key `<device_id>-temperature-degc`. Never fails; the warning of a failed
/// query is appended to `warnings`.
pub fn measure_operating_point(
    device_id: &str,
    source: &dyn MeasurementSource,
    warnings: &mut Vec<String>,
) -> InverterOperatingPoint {
    let key = format!("{device_id}-temperature-degc");
    let temperature = get_measured_value(source, &key, warnings);
    InverterOperatingPoint {
        temperature_degc: temperature_or_default(temperature),
    }
}
