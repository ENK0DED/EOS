//! `devices/settings/devicemeasurement.py`: reading device measurements for the device
//! settings.
//!
//! Python reads them asynchronously from the measurement subsystem
//! (`get_measurement().key_to_value(...)`, `eos-coremodel`). The port takes the source as
//! an argument, a [`MeasurementSource`], and reads synchronously.

/// `DEVICE_MEASUREMENT_MAX_AGE`: the maximum age of a measurement that is still taken as
/// current.
pub const DEVICE_MEASUREMENT_MAX_AGE: &str = "1 hour";

/// The measurements at one target datetime: `get_measurement().key_to_value(key=key,
/// target_datetime=target, time_window=to_duration(DEVICE_MEASUREMENT_MAX_AGE))`, followed
/// by `float(value)`.
///
/// The source is bound to the target datetime (Python: the argument, else now) and to the
/// maximum age [`DEVICE_MEASUREMENT_MAX_AGE`].
pub trait MeasurementSource {
    /// The value of a measurement key nearest to the target datetime, `None` if there is
    /// none within the maximum age.
    ///
    /// # Errors
    ///
    /// `str(exception)` of any exception of the measurement or of `float(value)`.
    fn key_to_value(&self, key: &str) -> Result<Option<f64>, String>;
}

/// `get_measured_value(key, target_datetime)`: the measured value, `None` if there is no
/// value or the measurement cannot be queried.
///
/// Python logs a failed query with `logger.warning(f"Device measurement '{key}' not
/// available: {exc}")`; the port appends that message to `warnings`.
pub fn get_measured_value(
    source: &dyn MeasurementSource,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    match source.key_to_value(key) {
        Ok(value) => value,
        Err(error) => {
            warnings.push(format!("Device measurement '{key}' not available: {error}"));
            None
        }
    }
}
