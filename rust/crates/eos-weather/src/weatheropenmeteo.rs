//! `prediction/weatheropenmeteo.py:WeatherOpenMeteo`.

use crate::request::{Source, forecast, object, set};
use crate::weatherabc::{MAX_ROWS, WeatherInputs, add_hours, datetime, water};
use eos_data::sequence::DataSequence;
use eos_data::timestamp::{datetime_in, instant_us, to_local};
use eos_data::{DataError, Result};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_requests::{ParamValue, Params, Transport};

/// `WeatherOpenMeteo.provider_id()`.
pub const PROVIDER_ID: &str = "OpenMeteo";
const MODULE: &str = "prediction.weatheropenmeteo";
const URL: &str = "https://api.open-meteo.com/v1/forecast";
const HOURLY: &[&str] = &[
    "temperature_2m",
    "relative_humidity_2m",
    "precipitation",
    "rain",
    "showers",
    "snowfall",
    "weather_code",
    "cloud_cover",
    "cloud_cover_low",
    "cloud_cover_mid",
    "cloud_cover_high",
    "pressure_msl",
    "surface_pressure",
    "wind_speed_10m",
    "wind_direction_10m",
    "wind_gusts_10m",
    "shortwave_radiation_instant",
    "direct_normal_irradiance_instant",
    "diffuse_radiation_instant",
    "dew_point_2m",
    "apparent_temperature",
    "precipitation_probability",
    "visibility",
    "sunshine_duration",
];

// Open-Meteo reports pressure in hPa and wind in km/h. No record field takes the gusts.
const MAPPING: &[(&str, &str)] = &[
    ("temperature_2m", "weather_temp_air"),
    ("relative_humidity_2m", "weather_relative_humidity"),
    ("precipitation", "weather_precip_amt"),
    ("cloud_cover", "weather_total_clouds"),
    ("cloud_cover_low", "weather_low_clouds"),
    ("cloud_cover_mid", "weather_medium_clouds"),
    ("cloud_cover_high", "weather_high_clouds"),
    ("pressure_msl", "weather_pressure"),
    ("wind_speed_10m", "weather_wind_speed"),
    ("wind_direction_10m", "weather_wind_direction"),
    ("shortwave_radiation_instant", "weather_ghi"),
    ("diffuse_radiation_instant", "weather_dhi"),
    ("direct_normal_irradiance_instant", "weather_dni"),
    ("dew_point_2m", "weather_dew_point"),
    ("apparent_temperature", "weather_feels_like"),
    ("precipitation_probability", "weather_precip_prob"),
    ("visibility", "weather_visibility"),
];

fn parameters(inputs: &WeatherInputs<'_>) -> Result<Params> {
    let mut params = vec![
        (
            "latitude",
            inputs.latitude.map_or(ParamValue::None, ParamValue::Float),
        ),
        (
            "longitude",
            inputs.longitude.map_or(ParamValue::None, ParamValue::Float),
        ),
        (
            "hourly",
            ParamValue::List(HOURLY.iter().copied().map(ParamValue::from).collect()),
        ),
        (
            "timezone",
            inputs.timezone.map_or(ParamValue::None, ParamValue::from),
        ),
    ];
    // Open-Meteo answers whole local days: count the days the horizon touches.
    let start = match inputs.timezone {
        Some(zone) => datetime_in(instant_us(&inputs.start)?, zone)?,
        None => to_local(&inputs.start)?,
    };
    let end = inputs.request_end(&start)?;
    let now = datetime(&Value::None, inputs.timezone)?;
    if start.n.ordinal() >= now.n.ordinal() {
        let days = end.n.ordinal() - start.n.ordinal() + 1;
        params.push(("forecast_days", ParamValue::Int(days.min(16))));
    } else {
        params.push(("start_date", ParamValue::Str(start.n.date_iso())));
        params.push(("end_date", ParamValue::Str(end.n.date_iso())));
        params.push(("models", ParamValue::from("best_match")));
    }
    Ok(Params::pairs(params))
}

fn short() -> DataError {
    DataError::new("IndexError", "list index out of range")
}

fn parse_row(hourly: &Dict, idx: usize) -> Result<Vec<(&'static str, Value)>> {
    let mut fields = Vec::with_capacity(MAPPING.len());
    for &(source, key) in MAPPING {
        let field = match hourly.get_str(source) {
            None => Value::None,
            Some(Value::List(values)) => values.get(idx).ok_or_else(short)?.clone(),
            Some(Value::Dict(_)) => return Err(DataError::key(idx.to_string())),
            Some(other) => {
                return Err(DataError::type_error(format!(
                    "'{}' object is not subscriptable",
                    other.type_name()
                )));
            }
        };
        fields.push((key, field));
    }
    Ok(fields)
}

// WAITING (eos-data provider)
/// `WeatherOpenMeteo._update_data`. Replace the returned range and calculate
/// water at the response hours independently of the start of the run.
pub fn update(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    let class = seq.record_class().clone();
    let ((first, last), records) = forecast(
        seq,
        inputs,
        transport,
        Source::OpenMeteo,
        URL,
        Some(parameters(inputs)?),
        |response, records| {
            let hourly = object(response)?;
            let times = hourly
                .get_str("time")
                .ok_or_else(|| DataError::key("time"))?;
            eos_log::info!(
                MODULE,
                "Using direct radiation values from Open-Meteo (GHI, DNI, DHI)"
            );
            let times = match times {
                Value::List(values) => values,
                other => {
                    return Err(DataError::type_error(format!(
                        "'{}' object is not subscriptable",
                        other.type_name()
                    )));
                }
            };
            if times.len() > MAX_ROWS {
                return Err(DataError::not_supported("Too many Open-Meteo hours"));
            }
            let first = datetime(times.first().ok_or_else(short)?, inputs.timezone)?;

            for (i, time) in times.iter().enumerate() {
                let mut row = class.create(vec![])?;
                let value = if matches!(time, Value::None) {
                    Value::None
                } else {
                    from_datetime(datetime(time, inputs.timezone)?)
                };
                class.set(&mut row, "date_time", value)?;
                for (key, value) in parse_row(hourly, i)? {
                    set(&class, &mut row, key, value)?;
                }
                // Optional visual metadata must never invalidate a usable forecast.
                if class.has_key("weather_condition")
                    && let Some(Value::List(codes)) = hourly.get_str("weather_code")
                    && let Some(Value::Int(code)) = codes.get(i)
                    && let Some(code @ 0..=99) = code.as_i64()
                {
                    class.set(&mut row, "weather_condition", format!("wmo:{code}").into())?;
                }
                records.push(row);
            }
            let last = datetime(times.last().ok_or_else(short)?, inputs.timezone)?;
            Ok((first, last))
        },
    )?;
    seq.delete_by_datetime(Some(&first), None)?;
    for record in records {
        seq.insert_by_datetime(record)?;
    }
    let radiation = seq.key_to_raw_series("weather_ghi", None, None, true)?;
    if radiation.index.is_empty() {
        eos_log::warning!(MODULE, "No GHI data received from Open-Meteo");
    }
    water(seq, first, Some(add_hours(&last, 1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn speed_and_pressure_keep_their_units_and_the_gusts_are_ignored() {
        let value = eos_coremodel::pyjson::loads(
            r#"{"wind_speed_10m":[3.5],"wind_gusts_10m":[9.5],"pressure_msl":[1001.5]}"#,
        )
        .unwrap();
        let fields = parse_row(object(&value).unwrap(), 0).unwrap();
        let values = |key| {
            fields
                .iter()
                .filter_map(|(k, v)| (*k == key).then_some(v))
                .collect::<Vec<_>>()
        };
        assert!(matches!(
            values("weather_wind_speed").as_slice(),
            [Value::Float(3.5)]
        ));
        assert!(matches!(
            values("weather_pressure").as_slice(),
            [Value::Float(1001.5)]
        ));
    }
}
