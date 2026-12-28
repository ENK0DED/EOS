//! `devices/settings/devicemeasurement.py`: reading device measurements for the device
//! settings.
//!
//! Python reads them asynchronously from the measurement subsystem
//! (`get_measurement().latest_reading(...)`). The port takes the source as
//! an argument, a [`MeasurementSource`], and reads synchronously.

/// `DEVICE_MEASUREMENT_MAX_AGE`: the maximum age of a measurement that is still taken as
/// current.
pub const DEVICE_MEASUREMENT_MAX_AGE: &str = "1 hour";

/// The measurements at one target datetime: `get_measurement().latest_reading(key=key,
/// target_datetime=target, max_age=to_duration(DEVICE_MEASUREMENT_MAX_AGE))`.
///
/// The source is bound to the target datetime (Python: the argument, else now) and to the
/// maximum age [`DEVICE_MEASUREMENT_MAX_AGE`].
pub trait MeasurementSource {
    /// The latest valid reading of a measurement key that is at most the maximum age older
    /// than the target datetime and not newer, `None` if there is none.
    ///
    /// # Errors
    ///
    /// `str(exception)` of any exception of the measurement.
    fn latest_reading(&self, key: &str) -> Result<Option<f64>, String>;
}

/// `get_measured_value(key, target_datetime)`: the latest valid reading, `None` if there is no
/// value or the measurement cannot be queried.
///
/// Python logs a failed query with `logger.warning(f"Device measurement '{key}' not
/// available: {exc}")`; the port appends that message to `warnings`.
pub fn get_measured_value(
    source: &dyn MeasurementSource,
    key: &str,
    warnings: &mut Vec<String>,
) -> Option<f64> {
    match source.latest_reading(key) {
        Ok(value) => value,
        Err(error) => {
            warnings.push(format!("Device measurement '{key}' not available: {error}"));
            None
        }
    }
}
