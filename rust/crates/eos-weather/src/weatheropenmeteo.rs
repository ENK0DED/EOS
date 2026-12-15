//! `prediction/weatheropenmeteo.py:WeatherOpenMeteo`.

use crate::request::{Source, forecast, object, scaled};
use crate::weatherabc::{HOUR, MAX_ROWS, WeatherInputs, add_hours, datetime, water};
use eos_data::sequence::DataSequence;
use eos_data::timestamp::{floor_div, instant_us, to_local};
use eos_data::{DataError, Result};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::objects::from_datetime;
use eos_requests::{ParamValue, Params, Transport};

/// `WeatherOpenMeteo.provider_id()`.
pub const PROVIDER_ID: &str = "OpenMeteo";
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

const MAPPING: &[(&str, &str, f64)] = &[
    ("temperature_2m", "weather_temp_air", 1.0),
    ("relative_humidity_2m", "weather_relative_humidity", 1.0),
    ("precipitation", "weather_precip_amt", 1.0),
    ("cloud_cover", "weather_total_clouds", 1.0),
    ("cloud_cover_low", "weather_low_clouds", 1.0),
    ("cloud_cover_mid", "weather_medium_clouds", 1.0),
    ("cloud_cover_high", "weather_high_clouds", 1.0),
    ("pressure_msl", "weather_pressure", 0.01),
    ("wind_speed_10m", "weather_wind_speed", 3.6),
    ("wind_direction_10m", "weather_wind_direction", 1.0),
    // key_from_description("Wind Gust Speed (kmph)") finds Wind Speed.
    // This later assignment overwrites even a present speed with a missing gust.
    ("wind_gusts_10m", "weather_wind_speed", 3.6),
    ("shortwave_radiation_instant", "weather_ghi", 1.0),
    ("diffuse_radiation_instant", "weather_dhi", 1.0),
    ("direct_normal_irradiance_instant", "weather_dni", 1.0),
    ("dew_point_2m", "weather_dew_point", 1.0),
    ("apparent_temperature", "weather_feels_like", 1.0),
    ("precipitation_probability", "weather_precip_prob", 1.0),
    ("visibility", "weather_visibility", 1.0),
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
    let start = to_local(&inputs.start)?;
    let end = inputs
        .end()?
        .as_ref()
        .map_or_else(eos_data::timestamp::now, to_local)?;
    let now = datetime(&Value::None, inputs.timezone)?;
    if start.n.ordinal() >= now.n.ordinal() {
        // Pendulum Interval.days is unsigned even when end (now for an unset
        // horizon) precedes start.
        let days = floor_div((instant_us(&end)? - instant_us(&start)?).abs(), 24 * HOUR) + 1;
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
    for &(source, key, factor) in MAPPING {
        let field = match hourly.get_str(source) {
            None => Value::None,
            Some(Value::List(values)) => scaled(values.get(idx).ok_or_else(short)?, factor)?,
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
            let times = match hourly
                .get_str("time")
                .ok_or_else(|| DataError::key("time"))?
            {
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
                    class.set(&mut row, key, value)?;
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
    water(seq, first, Some(add_hours(&last, 1)?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_gust_assignment_follows_the_speed_even_if_absent() {
        let value =
            eos_coremodel::pyjson::loads(r#"{"wind_speed_10m":[3],"pressure_msl":[100100]}"#)
                .unwrap();
        let fields = parse_row(object(&value).unwrap(), 0).unwrap();
        let speeds = fields
            .iter()
            .filter(|(k, _)| *k == "weather_wind_speed")
            .map(|(_, v)| v)
            .collect::<Vec<_>>();
        assert!(matches!(
            speeds.as_slice(),
            [Value::Float(10.8), Value::None]
        ));
        assert!(
            fields
                .iter()
                .any(|(k, v)| *k == "weather_pressure" && matches!(v, Value::Float(1001.0)))
        );
    }
}
