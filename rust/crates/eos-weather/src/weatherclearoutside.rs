//! `prediction/weatherclearoutside.py:WeatherClearOutside`.

use eos_data::record::{DataRecord, RecordClass};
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

const MODULE: &str = "prediction.weatherclearoutside";

static DATES: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Forecast: (\d{2}/\d{2}/\d{2}) to (\d{2}/\d{2}/\d{2})\b")
        .expect("constant dates pattern")
});
static ZONE: LazyLock<Regex> = LazyLock::new(|| {
    Regex::new(r"Timezone: UTC([+-][0-9]{1,2}\.[0-9]{1,2})\b").expect("constant zone pattern")
});

fn start(header: &str, latitude: f64, longitude: f64, first_hour: Option<u8>) -> Result<DateTime> {
    let dates = DATES.captures(header).ok_or_else(|| {
        schema(format!(
            "Could not extract forecast start and end dates from <h2>{header}</h2>."
        ))
    })?;
    let offset = ZONE.captures(header).and_then(|m| m[1].parse::<f64>().ok());
    let Some(offset) = offset.filter(|hours| (-12.0..=14.0).contains(hours)) else {
        return Err(schema("Could not extract forecast timezone."));
    };
    let location = Input::Tuple(vec![Input::Float(latitude), Input::Float(longitude)]);
    let Formatted::Text(zone) = to_timezone(&Input::None, &location, true, &Input::None)? else {
        return Err(schema("Missing timezone."));
    };
    let first = datetime(&Value::from(&dates[1]), Some(&zone))?;
    let last = datetime(&Value::from(&dates[2]), Some(&zone))?;
    if last.n.ordinal() < first.n.ordinal() {
        return Err(schema("Forecast ends before it starts."));
    }
    if let Some(hour) = first_hour {
        // The website labels rolling blocks in the heading's fixed UTC
        // offset. Start there, then advance by elapsed hours across DST.
        let midnight = datetime(&Value::from(&dates[1]), Some("UTC"))?;
        let delta = eos_numeric::py::round((f64::from(hour) - offset) * 3_600_000_000.)
            .ok_or_else(|| schema("Invalid forecast offset."))?;
        return eos_data::timestamp::datetime_in(instant_us(&midnight)? + delta, &zone);
    }
    Ok(first)
}

type Columns = Vec<(&'static str, Vec<Value>)>;

/// `WheaterDataClearOutsideMapping`: the field and the factor of a label. A label without
/// a field is `Some(None)`, one that is not in the mapping `None`.
fn mapped(name: &str) -> Option<Option<(&'static str, f64)>> {
    match name {
        "ISS Passover" => Some(None),
        "Visibility (miles)" => Some(Some(("weather_visibility", 1609.34))),
        "Wind Speed/Direction (mph)" => Some(Some(("weather_wind_speed", 1.60934))),
        _ => FIELDS
            .iter()
            .find(|(key, description)| *description == name && !COMPUTED.contains(key))
            .map(|(key, _)| Some((*key, 1.0))),
    }
}

/// Fields whose own label is not one of the page: it has other units, or the provider
/// computes them.
const COMPUTED: [&str; 7] = [
    "weather_visibility",
    "weather_wind_speed",
    "weather_wind_direction",
    "weather_preciptable_water",
    "weather_ghi",
    "weather_dni",
    "weather_dhi",
];

/// The message about a changed page of `size` bytes for the log. The error quotes the page
/// as the reference does; the log tells what is missing, and how much there was.
fn unquoted(message: &str, size: usize) -> String {
    if let Some((start, _)) = message.split_once(", got None from ") {
        return format!("{start}, got None from {size} bytes.");
    }
    if let Some((start, heading)) = message.split_once(" dates from ") {
        let heading = heading.trim_start_matches("<h2>");
        let length = heading.trim_end_matches("</h2>.").chars().count();
        return format!("{start} dates from a heading of {length} characters.");
    }
    if let Some((start, rest)) = message.split_once("detail `")
        && let Some((name, end)) = rest.split_once('`')
        && mapped(name).is_none()
        && !FIELDS.iter().any(|(_, description)| *description == name)
    {
        let length = name.chars().count();
        return format!("{start}an unexpected detail ({length} characters){end}");
    }
    message.to_owned()
}

fn parse_day(day: Day, number: usize) -> Result<(usize, Columns)> {
    for (index, (name, _)) in day.iter().enumerate() {
        if mapped(name).is_none() {
            eos_log::warning!(
                MODULE,
                "Clearoutside schema change. Unexpected detail name at index {index} \
                 ({} characters).",
                name.chars().count()
            );
        }
    }
    // A changed label is warned about first. Python reads the three required
    // columns before looking up any unknown label while building the first row.
    for required in [
        "Total Clouds (% Sky Obscured)",
        "Temperature (°C)",
        "Relative Humidity (%)",
    ] {
        if !day.iter().any(|(label, _)| label == required) {
            return Err(DataError::key(required));
        }
    }
    let mut columns = vec![];
    // Only ignore new rows when they supplement the existing forecast.
    // Unknown replacements must not silently drop a measurement.
    let mut unknown = None;
    let mut known = 0;
    let mut hours = None;
    for (name, items) in day {
        let Some(field) = mapped(&name) else {
            if FIELDS.iter().any(|(_, description)| *description == name) {
                return Err(DataError::key(name));
            }
            unknown.get_or_insert(name);
            continue;
        };
        known += 1;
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
        let Some((key, factor)) = field else { continue };
        let mut values = Vec::with_capacity(len);
        let mut directions = vec![];
        for item in items {
            if key == "weather_wind_speed" {
                let angle = item.angle.ok_or_else(|| {
                    schema("Can't extract direction angle for detail `Wind Direction (°)`.")
                })?;
                directions.push(Value::Float(angle));
            }
            let text = item.text;
            let value = float(&text).map(Value::Float).unwrap_or(Value::Str(text));
            values.push(scaled(&value, factor)?);
        }
        columns.push((key, values));
        if !directions.is_empty() {
            columns.push(("weather_wind_direction", directions));
        }
    }
    if known < 18
        && let Some(name) = unknown
    {
        return Err(DataError::key(name));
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
    class: &RecordClass,
    rows: &mut Vec<DataRecord>,
    inputs: &WeatherInputs<'_>,
    first: &DateTime,
    day: Day,
    number: usize,
) -> Result<()> {
    let (hours, columns) = parse_day(day, number)?;
    // The rolling seven-day page can end with an entirely empty last day.
    if hours == 0 {
        return Ok(());
    }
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
        rows.push(row);
    }
    Ok(())
}

/// `WeatherClearOutside._update_data`. Replace the range after checking the
/// entire response. A partial reply never replaces a prior forecast.
pub fn update(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_page(seq, inputs, transport, false)
}

/// Use the actual first hour displayed by the rolling site for native forecasts.
pub fn update_rolling(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
) -> Result<()> {
    update_page(seq, inputs, transport, true)
}

fn update_page(
    seq: &mut DataSequence,
    inputs: &WeatherInputs<'_>,
    transport: &dyn Transport,
    rolling: bool,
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
    let class = seq.record_class().clone();
    let (first, rows) = forecast(
        seq,
        inputs,
        transport,
        Source::ClearOutside,
        &url,
        None,
        |data, rows| {
            let mut parse = || {
                let Value::Bytes(bytes) = data else {
                    return Err(schema("Missing page."));
                };
                let page = page::read(bytes, rolling)?;
                let first = start(&page.header, latitude, longitude, page.first_hour)?;
                for (n, day) in page.days.into_iter().enumerate() {
                    write_day(&class, rows, inputs, &first, day?, n)?;
                }
                Ok(first)
            };
            parse().inspect_err(|e: &DataError| {
                if e.message.starts_with(page::CHANGED) {
                    let size = match data {
                        Value::Bytes(bytes) => bytes.len(),
                        _ => 0,
                    };
                    eos_log::error!(MODULE, "{}", unquoted(&e.message, size));
                }
            })
        },
    )?;
    seq.delete_by_datetime(Some(&first), None)?;
    for row in rows {
        seq.insert_by_datetime(row)?;
    }
    Ok(())
}
