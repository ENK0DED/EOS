//! `prediction/weatherclearoutside.py:WeatherClearOutside`.

use eos_data::sequence::DataSequence;
use eos_data::timestamp::instant_us;
use eos_data::{DataError, Result};
use eos_numeric::py::round_digits;
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::from_datetime;
use eos_requests::Transport;
use eos_time::datetime::DateTime;
use eos_time::datetimeutil::{Formatted, Input, to_timezone};
use eos_time::pystr::{float, float_repr};
use regex::Regex;
use std::sync::LazyLock;

use crate::page::{self, Day, schema};
use crate::request::{Source, forecast, scaled};
use crate::weatherabc::{
    FIELDS, WeatherInputs, add_hours, datetime, estimate_irradiance_from_cloud_cover,
    estimate_preciptable_water,
};

/// `WeatherClearOutside.provider_id()`.
pub const PROVIDER_ID: &str = "ClearOutside";

static DATES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Forecast: (\d{2}/\d{2}/\d{2}) to \d{2}/\d{2}/\d{2}")
        .expect("constant dates pattern")
});
static ZONE: LazyLock<Regex> =
    LazyLock::new(|| Regex::new(r"Timezone: UTC[+-]\d+\.\d+").expect("constant zone pattern"));

fn start(header: &str, latitude: f64, longitude: f64) -> Result<DateTime> {
    let dates = DATES.captures(header).ok_or_else(|| {
        schema(format!(
            "Could not extract forecast start and end dates from <h2>{header}</h2>."
        ))
    })?;
    if !ZONE.is_match(header) {
        return Err(schema("Could not extract forecast timezone."));
    }
    let location = Input::Tuple(vec![Input::Float(latitude), Input::Float(longitude)]);
    let Formatted::Text(zone) = to_timezone(&Input::None, &location, true, &Input::None)? else {
        return Err(schema("Missing timezone."));
    };
    datetime(&Value::from(&dates[1]), Some(&zone))
}

type Columns = Vec<(&'static str, Vec<Value>)>;

fn parse_day(day: Day, number: usize) -> Result<(usize, Columns)> {
    let count = day.labels.len();
    if count < 18 {
        return Err(schema(format!(
            "Unexpected number ({count}) of `fc_detail_label`."
        )));
    }
    if day.tables.len() != count + 1 {
        return Err(schema(format!(
            "Unexpected number ({}) of 'ul' for details {count}. Should be one extra only.",
            day.tables.len()
        )));
    }
    // A changed label is warned about first. Python reads the three required
    // columns before looking up any unknown label while building the first row.
    for required in [
        "Total Clouds (% Sky Obscured)",
        "Temperature (°C)",
        "Relative Humidity (%)",
    ] {
        if !day.labels.iter().any(|label| label == required) {
            return Err(DataError::key(required));
        }
    }
    let mut columns = vec![];
    let mut hours = None;
    for (name, items) in day.labels.into_iter().zip(day.tables.into_iter().skip(1)) {
        let len = items.len();
        if len > 24 || (number < 6 && len != 24) {
            return Err(schema(format!(
                "Unexpected number ({len}) of `li` for detail `{name}` data. Should be 24 or less on day 7. Table is invalid."
            )));
        }
        let previous = *hours.get_or_insert(len);
        if previous != len {
            return Err(schema(format!(
                "Number ({len}) of `li` for detail `{name}` data is different than last one {previous}. Table is invalid."
            )));
        }
        let (key, factor) = match name.as_str() {
            "ISS Passover" => continue,
            "Visibility (miles)" => ("weather_visibility", 1609.34),
            "Wind Speed/Direction (mph)" => ("weather_wind_speed", 1.60934),
            "Visibility (m)" | "Wind Speed (kmph)" | "Precipitable Water (cm)" => {
                return Err(DataError::key(&name));
            }
            "Preciptable Water (cm)" => ("weather_preciptable_water", 1.0),
            _ => (
                FIELDS
                    .iter()
                    .find(|(_, desc)| *desc == name)
                    .map(|&(key, _)| key)
                    .ok_or_else(|| DataError::key(&name))?,
                1.0,
            ),
        };
        let mut values = Vec::with_capacity(len);
        let mut directions = vec![];
        for item in items {
            if key == "weather_wind_speed" {
                let angle = item.angle.ok_or_else(|| {
                    schema("Can't extract direction angle for detail `Wind Direction (°)`.")
                })?;
                directions.push(Value::Float(angle));
            }
            let text = if matches!(key, "weather_precip_type" | "weather_frost_chance") {
                item.title.unwrap_or(item.text)
            } else {
                item.text
            };
            let value = float(&text).map(Value::Float).unwrap_or(Value::Str(text));
            values.push(scaled(&value, factor)?);
        }
        columns.push((key, values));
        if !directions.is_empty() {
            columns.push(("weather_wind_direction", directions));
        }
    }
    Ok((hours.unwrap_or(0), columns))
}

fn numbers(columns: &Columns, key: &str, name: &str, operation: &str) -> Result<Vec<f64>> {
    let (_, values) = columns
        .iter()
        .rev()
        .find(|(k, _)| *k == key)
        .ok_or_else(|| DataError::key(name))?;
    values
        .iter()
        .map(|value| match value {
            Value::Float(x) => Ok(*x),
            _ => Err(DataError::type_error(format!(
                "unsupported operand type(s) for {operation}: 'str' and 'float'"
            ))),
        })
        .collect()
}

fn write_day(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    first: &DateTime,
    day: Day,
    number: usize,
) -> Result<()> {
    let (hours, columns) = parse_day(day, number)?;
    // to_duration("N days M hours") constructs elapsed seconds, even across DST.
    let dates = (0..hours)
        .map(|hour| add_hours(first, (number * 24 + hour) as i64))
        .collect::<Result<Vec<_>>>()?;
    let times = dates.iter().map(instant_us).collect::<Result<Vec<_>>>()?;
    let cover = numbers(
        &columns,
        "weather_total_clouds",
        "Total Clouds (% Sky Obscured)",
        "/",
    )?;
    let light = estimate_irradiance_from_cloud_cover(inputs, &times, &cover)?;
    let temp = numbers(&columns, "weather_temp_air", "Temperature (°C)", "+")?;
    let rh = numbers(
        &columns,
        "weather_relative_humidity",
        "Relative Humidity (%)",
        "*",
    )?;
    let class = seq.record_class().clone();
    for (i, date) in dates.into_iter().enumerate() {
        let mut row = class.create(vec![])?;
        for (key, values) in &columns {
            class.set(&mut row, key, values[i].clone())?;
        }
        class.set(&mut row, "date_time", from_datetime(date))?;
        // parse_day checked all column lengths. pvlib returns one triple per time.
        for (key, x) in [
            ("weather_ghi", light.ghi[i]),
            ("weather_dni", light.dni[i]),
            ("weather_dhi", light.dhi[i]),
            (
                "weather_preciptable_water",
                estimate_preciptable_water(temp[i], rh[i]),
            ),
        ] {
            class.set(&mut row, key, Value::Float(x))?;
        }
        seq.insert_by_datetime(row)?;
    }
    Ok(())
}

// WAITING (eos-data provider)
/// `WeatherClearOutside._update_data`. Replace the range after checking the
/// header and day count. An error on a later day leaves earlier days stored.
pub fn update(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    let (Some(latitude), Some(longitude)) = (inputs.latitude, inputs.longitude) else {
        return Err(DataError::type_error(
            "type NoneType doesn't define __round__ method",
        ));
    };
    let url = format!(
        "https://clearoutside.com/forecast/{}/{}?desktop=true",
        float_repr(round_digits(latitude, 2)),
        float_repr(round_digits(longitude, 2))
    );
    let Value::Bytes(bytes) = forecast(seq, inputs, transport, Source::ClearOutside, &url, None)?
    else {
        return Err(schema("Missing page."));
    };
    let (header, days) = page::read(&bytes)?;
    let first = start(&header, latitude, longitude)?;
    if days.len() != 7 {
        return Err(schema(format!(
            "Found {} day tables, expected 7.",
            days.len()
        )));
    }
    seq.delete_by_datetime(Some(&first), None)?;
    for (n, day) in days.into_iter().enumerate() {
        write_day(seq, inputs, &first, day, n)?;
    }
    Ok(())
}
