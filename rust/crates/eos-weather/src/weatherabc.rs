//! `prediction/weatherabc.py`: record class, provider inputs and derived fields.

use std::cell::Cell;

use eos_cache::coreabc::Registry;
use eos_data::record::RecordClass;
use eos_data::sequence::{DataSequence, SeriesQuery};
use eos_data::series::{Column, Series};
use eos_data::timestamp::{DbTimestamp, instant_us};
use eos_data::{DataError, Result};
pub use eos_pvlib::prediction::weatherabc::estimate_preciptable_water;
use eos_pvlib::prediction::weatherabc::{self, EstimatedIrradiance};
use eos_pvlib::times::{DatetimeIndex, Unit};
use eos_pydantic::schema::{Field, Type};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_time::value::to_input;
use eos_time::datetime::{DateTime, Units};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::timedelta::Num;

/// Fields in declaration order. The spellings of `preciptable` and `kmph` are significant.
pub const FIELDS: &[(&str, &str)] = &[
    ("weather_total_clouds", "Total Clouds (% Sky Obscured)"),
    ("weather_low_clouds", "Low Clouds (% Sky Obscured)"),
    ("weather_medium_clouds", "Medium Clouds (% Sky Obscured)"),
    ("weather_high_clouds", "High Clouds (% Sky Obscured)"),
    ("weather_visibility", "Visibility (m)"),
    ("weather_fog", "Fog (%)"),
    ("weather_precip_type", "Precipitation Type"),
    ("weather_precip_prob", "Precipitation Probability (%)"),
    ("weather_precip_amt", "Precipitation Amount (mm)"),
    ("weather_preciptable_water", "Precipitable Water (cm)"),
    ("weather_wind_speed", "Wind Speed (kmph)"),
    ("weather_wind_direction", "Wind Direction (°)"),
    ("weather_frost_chance", "Chance of Frost"),
    ("weather_temp_air", "Temperature (°C)"),
    ("weather_feels_like", "Feels Like (°C)"),
    ("weather_dew_point", "Dew Point (°C)"),
    ("weather_relative_humidity", "Relative Humidity (%)"),
    ("weather_pressure", "Pressure (mb)"),
    ("weather_ozone", "Ozone (du)"),
    ("weather_ghi", "Global Horizontal Irradiance (W/m2)"),
    ("weather_dni", "Direct Normal Irradiance (W/m2)"),
    ("weather_dhi", "Diffuse Horizontal Irradiance (W/m2)"),
];

/// `WeatherDataRecord`, including its inherited date-time and configured data.
#[must_use]
pub fn record_class() -> RecordClass {
    weather_class(false)
}

/// Native forecasts also retain the provider's categorical observation, without
/// changing the reference record or the numerical inputs to the energy models.
#[must_use]
pub fn native_record_class() -> RecordClass {
    weather_class(true)
}

fn weather_class(native: bool) -> RecordClass {
    RecordClass::new("WeatherDataRecord", None, &[], |builder| {
        let mut builder = builder
            .module("akkudoktoreos.prediction.weatherabc")
            .qualname("WeatherDataRecord");
        for &(name, description) in FIELDS {
            let ty = if matches!(name, "weather_precip_type" | "weather_frost_chance") {
                Type::Str
            } else {
                Type::Float
            };
            let mut field = Field::default(Value::None);
            field.json_schema_extra = Some(Value::Dict(Dict::from_str_pairs(vec![(
                "description".into(),
                Value::from(description),
            )])));
            builder = builder.field(name, Type::Optional(Box::new(ty)), field);
        }
        if native {
            builder = builder.field(
                "weather_condition",
                Type::Optional(Box::new(Type::Str)),
                Field::default(Value::None),
            );
        }
        builder
    })
}

/// The two pvlib file lookups at `eos_pvlib::location::grid_cell(latitude, longitude)`.
#[derive(Clone, Copy)]
pub struct SkyData {
    /// Byte of Altitude.h5.
    pub altitude: u8,
    /// Monthly bytes of LinkeTurbidities.h5.
    pub turbidity: [u8; 12],
}

/// Inputs read by the three providers. The clock comes from the current eos-time context.
pub struct WeatherInputs<'a> {
    /// Configured latitude, degrees.
    pub latitude: Option<f64>,
    /// Configured longitude, degrees.
    pub longitude: Option<f64>,
    /// Configured IANA time zone.
    pub timezone: Option<&'a str>,
    /// Run start, in the EMS zone.
    pub start: DateTime,
    /// Prediction horizon, hours.
    pub hours: Option<i64>,
    /// Grid data required only by BrightSky and ClearOutside.
    pub sky: Option<SkyData>,
    /// Process registry with the cache folder hook of eos-cache.
    pub registry: &'a Registry,
    /// Bypass the request cache.
    pub force_update: bool,
    /// A fresh response sets this even if processing later fails. Initialize
    /// to None per call. After success, None means a hit, so keep the previous
    /// success time. Ignore this cell on failure.
    pub update_datetime: &'a Cell<Option<DateTime>>,
}

pub(crate) const HOUR: i64 = 3_600_000_000;
pub(crate) const MAX_HOURS: i64 = 8_784;
pub(crate) const MAX_ROWS: usize = 4096;

impl WeatherInputs<'_> {
    /// `predictionabc.py:PredictionProvider.end_datetime`, including its DST adjustment.
    pub fn end(&self) -> Result<Option<DateTime>> {
        let Some(hours) = self.horizon()? else {
            return Ok(None);
        };
        let end = add_hours(&self.start, hours)?;
        let change = (end.offset()?.unwrap_or(0) - self.start.offset()?.unwrap_or(0)) / 3600;
        add_hours(&end, -change).map(Some)
    }

    /// End of the period to request. The horizon has `prediction.hours` full hours, also
    /// over a clock change. A response is reused for an hour (`REQUEST_CACHE_TTL`), also by
    /// a run whose horizon ends later.
    pub(crate) fn request_end(&self, start: &DateTime) -> Result<DateTime> {
        add_hours(start, self.horizon()?.unwrap_or(0) + 1)
    }

    fn horizon(&self) -> Result<Option<i64>> {
        let hours = self.hours.filter(|&h| h != 0);
        if hours.is_some_and(|h| !(1..=MAX_HOURS).contains(&h)) {
            return Err(DataError::not_supported(
                "Weather horizon must be within one year",
            ));
        }
        Ok(hours)
    }
}

pub(crate) fn add_hours(start: &DateTime, hours: i64) -> Result<DateTime> {
    Ok(start.add(&Units {
        hours: Num::Int(hours),
        ..Units::default()
    })?)
}

pub(crate) fn datetime(value: &Value, zone: Option<&str>) -> Result<DateTime> {
    if matches!(value, Value::Str(s) if s.len() > 128)
        || matches!(value, Value::List(_) | Value::Dict(_))
    {
        return Err(DataError::value("Invalid weather timestamp"));
    }
    let input = to_input(value).ok_or_else(|| DataError::value("Invalid weather timestamp"))?;
    match to_datetime(
        &input,
        &Input::None,
        &zone.map_or(Input::None, |z| Input::Str(z.into())),
        false,
        false,
    )
    .map_err(|e| eos_data::foreign::unread("The time", value, e))?
    {
        Formatted::Value(dt) => Ok(dt),
        _ => Err(DataError::runtime("to_datetime returned text")),
    }
}

/// `WeatherProvider.estimate_irradiance_from_cloud_cover` at UTC instants (microseconds).
/// Rejects an invalid grid cell, a time outside pvlib's range or a mismatched column.
pub fn estimate_irradiance_from_cloud_cover(
    inputs: &WeatherInputs<'_>,
    times: &[i64],
    cover: &[f64],
) -> Result<EstimatedIrradiance> {
    if times.len() != cover.len() || times.len() > 100_000 {
        return Err(DataError::value("Invalid weather cloud series length"));
    }
    let (Some(latitude), Some(longitude)) = (inputs.latitude, inputs.longitude) else {
        return Err(DataError::type_error(
            "unsupported operand type(s) for -: 'NoneType' and 'float'",
        ));
    };
    let sky = inputs
        .sky
        .ok_or_else(|| DataError::value("Missing pvlib altitude and turbidity data"))?;
    let ns = times
        .iter()
        .map(|t| {
            t.checked_mul(1000)
                .ok_or_else(|| DataError::value("Weather instant outside pvlib range"))
        })
        .collect::<Result<_>>()?;
    let index =
        DatetimeIndex::new(ns, Unit::Microsecond).map_err(|e| DataError::value(e.to_string()))?;
    weatherabc::estimate_irradiance_from_cloud_cover(
        latitude,
        longitude,
        &index,
        cover,
        35.0,
        sky.altitude,
        &sky.turbidity,
    )
    .map_err(|e| DataError::value(e.to_string()))
}

pub(crate) fn write_column(
    seq: &mut DataSequence,
    key: &str,
    index: Vec<i64>,
    values: Vec<f64>,
) -> Result<()> {
    if values.len() != index.len() {
        return Err(DataError::value(format!(
            "Length of values ({}) does not match length of index ({})",
            values.len(),
            index.len()
        )));
    }
    seq.key_from_series(key, &Series::new(None, index, Column::Float(values)))
}

/// The common hourly PWAT calculation of the two JSON providers. Their grids differ.
pub(crate) fn water(seq: &mut DataSequence, start: DateTime, end: Option<DateTime>) -> Result<()> {
    let first = instant_us(&start)?;
    let stop = match end.as_ref() {
        Some(dt) => instant_us(dt)?,
        None => seq.db_timestamp_range()?.1.map_or(first, |ts| ts.instant()),
    };
    // key_to_array adds the adjacent records for interpolation before it
    // truncates to the requested grid. Bound that span too.
    let before = seq
        .db_previous_timestamp(DbTimestamp::from_instant(first))?
        .map_or(first, |ts| ts.instant());
    let after = seq
        .db_next_timestamp(DbTimestamp::from_instant(stop))?
        .map_or(stop, |ts| ts.instant());
    if after.abs_diff(before) > 100_000 * HOUR as u64 {
        return Err(DataError::not_supported(
            "Weather interpolation context exceeds 100000 hours",
        ));
    }
    if stop.abs_diff(first) > (MAX_HOURS as u64 + 24) * HOUR as u64 {
        return Err(DataError::not_supported(
            "Weather time span exceeds one year",
        ));
    }
    let query = SeriesQuery {
        start: Some(start),
        end,
        ..SeriesQuery::default()
    };
    let temp = seq.key_to_array("weather_temp_air", &query)?.as_floats();
    if temp.iter().any(|x| x.is_nan()) {
        return Ok(());
    }
    let rh = seq
        .key_to_array("weather_relative_humidity", &query)?
        .as_floats();
    if rh.iter().any(|x| x.is_nan()) {
        return Ok(());
    }
    if query.end.is_none() {
        return Err(DataError::value("Prediction end datetime is not available"));
    }
    let values = temp
        .into_iter()
        .zip(rh)
        .map(|(t, h)| estimate_preciptable_water(t, h))
        .collect();
    write_column(
        seq,
        "weather_preciptable_water",
        (first..stop).step_by(HOUR as usize).collect(),
        values,
    )
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_data::timestamp::datetime_utc;

    #[test]
    fn far_apart_samples_cannot_expand_into_an_unbounded_grid() {
        let mut seq = DataSequence::new(record_class(), "weather");
        let first = datetime_utc(0).unwrap();
        let far = datetime_utc(500_000 * HOUR).unwrap();
        assert!(water(&mut seq, first.clone(), Some(far.clone())).is_err());
        seq.update_value(&far, vec![("weather_temp_air".into(), Value::Float(10.0))])
            .unwrap();
        assert!(water(&mut seq, first, Some(datetime_utc(HOUR).unwrap())).is_err());
    }

    #[test]
    fn the_record_keeps_the_fuzzy_matches_used_in_the_provider_mappings() {
        let class = record_class();
        for (description, expected) in [
            ("Preciptable Water (cm)", "weather_preciptable_water"),
            ("Wind Gust Speed (kmph)", "weather_wind_speed"),
        ] {
            assert_eq!(
                class
                    .key_from_description(description, 0.8)
                    .unwrap()
                    .as_deref(),
                Some(expected)
            );
        }
    }
}
