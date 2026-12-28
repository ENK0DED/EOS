//! Bind configured channels and device keys to a measurement sequence.

use crate::config::ConfigEos;
use eos_data::{DataError, Result, measurement::Measurement, sequence::SequenceSettings};
use eos_measurement::energy::Quantity;
use eos_pydantic::value::Value;

/// What each sensor of the thermal zones and heat sources measures.
type Sensors = Vec<(String, Quantity)>;

fn field<'a>(value: Option<&'a Value>, name: &str) -> Option<&'a Value> {
    match value? {
        Value::Model(model) => model.get(name),
        Value::Dict(dict) => dict.get_str(name),
        _ => None,
    }
}

fn items(value: Option<&Value>) -> impl Iterator<Item = &Value> {
    let dict = match value {
        Some(Value::Dict(dict)) => Some(dict),
        _ => None,
    };
    dict.into_iter()
        .flat_map(|d| d.iter().map(|(_, item)| item))
}

/// `ThermalCommonSettings.measurement_quantities`, then
/// `HeatSourceCommonSettings.measurement_quantities` of `devices.heat_sources`.
fn sensors(config: &ConfigEos) -> Sensors {
    const TEMPERATURE: Quantity = Quantity::Temperature;
    let mut sensors = Vec::new();
    let mut add = |group: Option<&Value>, names: &[(&str, Quantity)]| {
        for (name, quantity) in names {
            if let Some(key) = field(group, name).and_then(Value::as_str_like)
                && !key.is_empty()
            {
                sensors.push((key.to_owned(), *quantity));
            }
        }
    };
    for zone in items(field(config.section("thermal"), "zones")) {
        add(
            Some(zone),
            &[
                ("room_temperature_measurement_key", TEMPERATURE),
                ("presence_measurement_key", Quantity::Presence),
                ("outdoor_temperature_measurement_key", TEMPERATURE),
                ("target_measurement_key", TEMPERATURE),
            ],
        );
        add(
            field(Some(zone), "distribution_measurements"),
            &[
                ("air_temperature_measurement_key", TEMPERATURE),
                ("water_temperature_measurement_key", TEMPERATURE),
                ("emitter_temperature_measurement_key", TEMPERATURE),
                ("buffer_temperature_measurement_key", TEMPERATURE),
            ],
        );
    }
    for source in items(field(config.section("devices"), "heat_sources")) {
        add(
            Some(source),
            &[
                ("electric_power_measurement_key", Quantity::Power),
                ("thermal_power_measurement_key", Quantity::Power),
            ],
        );
        add(
            field(Some(source), "heat_pump"),
            &[
                ("delivery_temperature_measurement_key", TEMPERATURE),
                ("source_temperature_measurement_key", TEMPERATURE),
            ],
        );
    }
    sensors
}

/// MeasurementDataRecord.configured_data_keys adds computed device keys and the sensors
/// of the thermal planning to the channels and legacy meters that Measurement reads from
/// its settings.
///
/// # Errors
/// Missing measurement settings or invalid device measurement keys.
fn settings(config: &ConfigEos) -> Result<(&Value, Vec<String>, Sensors)> {
    let section = config
        .section("measurement")
        .ok_or_else(|| DataError::runtime("Missing measurement settings"))?;
    let Value::List(keys) = config
        .get_nested_value("devices/measurement_keys")
        .map_err(DataError::from_model)?
    else {
        return Err(DataError::type_error("Expected device measurement keys"));
    };
    let sensors = sensors(config);
    let sensor_keys = sensors.iter().map(|(key, _)| Value::from(key.as_str()));
    let keys = keys
        .into_iter()
        .chain(sensor_keys)
        .map(|key| match key {
            Value::Str(name) => Ok(name),
            _ => Err(DataError::type_error("Expected a device measurement key")),
        })
        .collect::<Result<_>>()?;
    Ok((section, keys, sensors))
}

/// Construct the measurement sequence. Attach its store and load history separately.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn create(config: &ConfigEos, common: SequenceSettings) -> Result<Measurement> {
    let (section, keys, sensors) = settings(config)?;
    let mut measurement = Measurement::with_settings(section, &keys, common)?;
    measurement.set_sensors(sensors);
    Ok(measurement)
}

/// Validate new channels before changing any live sequence or storage settings.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn prepare(
    config: &ConfigEos,
) -> Result<impl FnOnce(&mut Measurement, SequenceSettings) + use<>> {
    let (section, keys, sensors) = settings(config)?;
    let reconfigure = Measurement::prepare_reconfigure(section, &keys)?;
    Ok(move |measurement: &mut Measurement, common| {
        reconfigure(measurement, common);
        measurement.set_sensors(sensors);
    })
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
