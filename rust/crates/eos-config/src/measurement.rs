//! Bind configured channels and device keys to a measurement sequence.

use crate::config::ConfigEos;
use eos_data::{DataError, Result, measurement::Measurement, sequence::SequenceSettings};
use eos_pydantic::value::Value;

/// MeasurementDataRecord.configured_data_keys adds computed device keys to
/// the channels and legacy meters that Measurement reads from its settings.
///
/// # Errors
/// Missing measurement settings or invalid device measurement keys.
fn settings(config: &ConfigEos) -> Result<(&Value, Vec<String>)> {
    let section = config
        .section("measurement")
        .ok_or_else(|| DataError::runtime("Missing measurement settings"))?;
    let Value::List(keys) = config
        .get_nested_value("devices/measurement_keys")
        .map_err(DataError::from_model)?
    else {
        return Err(DataError::type_error("Expected device measurement keys"));
    };
    let keys = keys
        .into_iter()
        .map(|key| match key {
            Value::Str(name) => Ok(name),
            _ => Err(DataError::type_error("Expected a device measurement key")),
        })
        .collect::<Result<_>>()?;
    Ok((section, keys))
}

/// Construct the measurement sequence. Attach its store and load history separately.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn create(config: &ConfigEos, common: SequenceSettings) -> Result<Measurement> {
    let (section, keys) = settings(config)?;
    Measurement::with_settings(section, &keys, common)
}

/// Validate new channels before changing any live sequence or storage settings.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn prepare(
    config: &ConfigEos,
) -> Result<impl FnOnce(&mut Measurement, SequenceSettings) + use<>> {
    let (section, keys) = settings(config)?;
    Measurement::prepare_reconfigure(section, &keys)
}

/// Refresh keys without replacing the sequence, pending edits or store.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn refresh(
    config: &ConfigEos,
    measurement: &mut Measurement,
    common: SequenceSettings,
) -> Result<()> {
    prepare(config)?(measurement, common);
    Ok(())
}
