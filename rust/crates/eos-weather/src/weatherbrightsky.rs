//! `prediction/weatherbrightsky.py:WeatherBrightSky`.

use eos_data::sequence::DataSequence;
use eos_data::timestamp::iso_string;
use eos_data::{DataError, Result};
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::from_datetime;
use eos_requests::Transport;
use eos_time::pystr::float_repr;

use crate::request::{Source, forecast, object, scaled};
use crate::weatherabc::{
    MAX_ROWS, WeatherInputs, datetime, estimate_irradiance_from_cloud_cover, water, write_column,
};

/// `WeatherBrightSky.provider_id()`.
pub const PROVIDER_ID: &str = "BrightSky";

const MAPPING: &[(&str, &str)] = &[
    ("precipitation", "weather_precip_amt"),
    ("pressure_msl", "weather_pressure"),
    ("temperature", "weather_temp_air"),
    ("wind_direction", "weather_wind_direction"),
    ("wind_speed", "weather_wind_speed"),
    ("cloud_cover", "weather_total_clouds"),
    ("dew_point", "weather_dew_point"),
    ("relative_humidity", "weather_relative_humidity"),
    ("visibility", "weather_visibility"),
    ("precipitation_probability", "weather_precip_prob"),
    ("solar", "weather_ghi"),
];

fn parse_row(row: &Value, zone: Option<&str>) -> Result<Vec<(&'static str, Value)>> {
    let dict = object(row)?;
    let get = |key: &str| dict.get_str(key).ok_or_else(|| DataError::key(key));
    let time = get("timestamp")?;
    let date = if matches!(time, Value::None) {
        Value::None
    } else {
        from_datetime(datetime(time, zone)?)
    };
    let mut fields = vec![("date_time", date)];
    for &(source, key) in MAPPING {
        let value = get(source)?;
        // The factor is a Python integer. A string therefore repeats before
        // validation, but bound this unusual malformed-input case.
        let field = if source == "solar" {
            match value {
                Value::Str(s) if s.len() <= 128 => Value::Str(s.repeat(1000)),
                _ => scaled(value, 1000.0)?,
            }
        } else {
            value.clone()
        };
        fields.push((key, field));
    }
    Ok(fields)
}

// WAITING (eos-data provider)
/// `WeatherBrightSky._update_data`. Merge in service order, recompute radiation
/// over *all* stored clouds, then PWAT over the run grid.
pub fn update(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    let end = inputs.end()?;
    let url = format!(
        "https://api.brightsky.dev/weather?lat={}&lon={}&date={}&last_date={}&tz={}",
        inputs.latitude.map_or_else(|| "None".into(), float_repr),
        inputs.longitude.map_or_else(|| "None".into(), float_repr),
        iso_string(&inputs.start)?,
        end.as_ref()
            .map_or_else(|| iso_string(&eos_data::timestamp::now()?), iso_string)?,
        inputs.timezone.unwrap_or("None")
    );
    let class = seq.record_class().clone();
    let (_, records) = forecast(
        seq,
        inputs,
        transport,
        Source::BrightSky,
        &url,
        None,
        |response, records| {
            let rows = match response {
                Value::List(items) => items.as_slice(),
                Value::Dict(d) if d.is_empty() => &[],
                Value::Str(s) if s.is_empty() => &[],
                Value::Dict(_) | Value::Str(_) => {
                    return Err(DataError::type_error(
                        "string indices must be integers, not 'str'",
                    ));
                }
                _ => {
                    return Err(DataError::type_error(format!(
                        "'{}' object is not iterable",
                        response.type_name()
                    )));
                }
            };
            if rows.len() > MAX_ROWS {
                return Err(DataError::not_supported("Too many BrightSky hours"));
            }
            for row in rows {
                let mut record = class.create(vec![])?;
                for (key, value) in parse_row(row, inputs.timezone)? {
                    class.set(&mut record, key, value)?;
                }
                if class.has_key("weather_condition") {
                    let data = object(row)?;
                    let label = |key| {
                        data.get_str(key)
                            .and_then(Value::as_str_like)
                            .map(str::trim)
                            .filter(|s| !s.is_empty() && s.len() <= 64)
                    };
                    if let Some(condition) = label("condition").or_else(|| label("icon")) {
                        class.set(&mut record, "weather_condition", Value::from(condition))?;
                    }
                }
                records.push(record);
            }
            Ok(())
        },
    )?;
    for record in records {
        seq.insert_by_datetime(record)?;
    }
    let clouds = seq.key_to_raw_series("weather_total_clouds", None, None, true)?;
    let light =
        estimate_irradiance_from_cloud_cover(inputs, &clouds.index, &clouds.values.as_floats())?;
    write_column(seq, "weather_ghi", clouds.index.clone(), light.ghi)?;
    write_column(seq, "weather_dni", clouds.index.clone(), light.dni)?;
    write_column(seq, "weather_dhi", clouds.index, light.dhi)?;
    water(seq, inputs.start.clone(), end)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_row_needs_all_mapped_keys_and_a_short_timestamp() {
        let value =
            eos_coremodel::pyjson::loads(r#"{"timestamp":"2024-10-25T22:00:00Z"}"#).unwrap();
        assert_eq!(
            parse_row(&value, Some("UTC")).unwrap_err(),
            DataError::key("precipitation")
        );
        assert!(datetime(&Value::Str("9".repeat(129)), Some("UTC")).is_err());
    }
}
