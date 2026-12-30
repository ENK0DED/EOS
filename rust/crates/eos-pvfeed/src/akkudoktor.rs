//! prediction/pvforecastakkudoktor.py. Remote hourly forecasts and measured AC.
use super::*;
use eos_data::timestamp::Bound;
use eos_numeric::py;
use eos_pydantic::schema::{FieldValidatorFn, ModelBuilder, ModelClass};
use eos_requests::{Arguments, ParamValue, Params, Seconds, Timeout, Transport};
use eos_time::datetimeutil::compare_datetimes;
use std::sync::Arc;
/// PVForecastAkkudoktor.provider_id.
pub const ID: &str = "PVForecastAkkudoktor";
const MODULE: &str = "prediction.pvforecastakkudoktor";
/// Configuration paths used by predictionabc.cache_request.
pub const CACHE_PATHS: &[&str] = &[
    "general/latitude",
    "general/longitude",
    "general/timezone",
    "pvforecast/planes",
];
/// Measured power, preferred even at zero.
pub const MEASURED: &str = "pvforecastakkudoktor_ac_power_measured";
/// Wind speed at 10 m.
pub const WIND: &str = "pvforecastakkudoktor_wind_speed_10m";
/// Ambient temperature.
pub const TEMP: &str = "pvforecastakkudoktor_temp_air";
/// Measured power with forecast fallback.
pub const ANY: &str = "pvforecastakkudoktor_ac_power_any";

pub(super) fn extend(mut b: ModelBuilder) -> ModelBuilder {
    for (key, description) in [
        (MEASURED, "Total AC power measured (W)"),
        (WIND, "Wind Speed 10m (kmph)"),
        (TEMP, "Temperature (°C)"),
    ] {
        b = b.field(
            key,
            Type::optional(Type::Float),
            Field::default(Value::None).description(description),
        )
    }
    b.computed_field(
        ANY,
        Type::optional(Type::Float),
        Some("Returns the AC power."),
        |m| {
            m.get(MEASURED)
                .filter(|v| !matches!(v, Value::None))
                .or_else(|| m.get(AC))
                .cloned()
                .unwrap_or(Value::None)
        },
    )
}
/// Configuration, time window and source of cache-busting latitude offsets.
pub struct AkkudoktorInputs<'a> {
    /// Site, planes and location zone.
    pub site: PlaneInputs<'a>,
    /// EMS start.
    pub start: &'a DateTime,
    /// Prediction hours.
    pub hours: i64,
    /// Latitude perturbation in degrees. Python draws per request. Wattwerk
    /// supplies a common value for the whole site and forecast hour.
    pub latitude_offset: &'a dyn Fn() -> f64,
}
fn schema() -> Arc<ModelClass> {
    let builder = |name: &str| {
        ModelBuilder::new(name).config(eos_coremodel::pydantic::pydantic_base_config())
    };
    let horizon = builder("AkkudoktorForecastHorizon")
        .field("altitude", Type::Int, Field::required())
        .field("azimuthFrom", Type::Float, Field::required())
        .field("azimuthTo", Type::Float, Field::required())
        .build();
    let mut meta = builder("AkkudoktorForecastMeta");
    for (key, ty) in [
        ("lat", Type::Float),
        ("lon", Type::Float),
        ("power", Type::list(Type::Int)),
        ("azimuth", Type::list(Type::Int)),
        ("tilt", Type::list(Type::Int)),
        ("timezone", Type::Str),
        ("albedo", Type::Float),
        ("past_days", Type::Int),
        ("inverterEfficiency", Type::Float),
        ("powerInverter", Type::list(Type::Int)),
        ("cellCoEff", Type::Float),
        ("range", Type::Bool),
        ("horizont", Type::list(Type::list(Type::Model(horizon)))),
        ("horizontString", Type::list(Type::Str)),
    ] {
        meta = meta.field(key, ty, Field::required());
    }
    let meta = meta
        .field_validator(
            &["power", "azimuth", "tilt", "powerInverter"],
            "ensure_list",
            FieldValidatorFn::Before(Arc::new(|v, _| {
                Ok(if matches!(v, Value::List(_)) {
                    v.clone()
                } else {
                    Value::List(vec![v.clone()])
                })
            })),
        )
        .field_validator(
            &["horizont"],
            "normalize_horizont",
            FieldValidatorFn::Before(Arc::new(|v, _| {
                Ok(if matches!(list(v).first(), Some(Value::Dict(_))) {
                    Value::List(vec![v.clone()])
                } else {
                    v.clone()
                })
            })),
        )
        .field_validator(
            &["horizontString"],
            "parse_horizont_string",
            FieldValidatorFn::Before(Arc::new(|v, _| {
                Ok(if let Value::Str(s) = v {
                    Value::List(s.split(',').map(|x| Value::from(pystr::strip(x))).collect())
                } else {
                    v.clone()
                })
            })),
        )
        .build();
    let mut row = builder("AkkudoktorForecastValue")
        .field("datetime", Type::Str, Field::required())
        .field("dcPower", Type::Float, Field::required())
        .field("power", Type::Float, Field::required());
    for name in [
        "sunTilt",
        "sunAzimuth",
        "temperature",
        "relativehumidity_2m",
        "windspeed_10m",
    ] {
        row = row.field(name, Type::optional(Type::Float), Field::required());
    }
    builder("AkkudoktorForecast")
        .field("meta", Type::Model(meta), Field::required())
        .field(
            "values",
            Type::list(Type::list(Type::Model(row.build()))),
            Field::required(),
        )
        .build()
}
/// An answer that is not as expected, logged and raised.
fn schema_change(text: String) -> DataError {
    eos_log::error!(MODULE, "Akkudoktor schema change: {text}");
    DataError::value(text)
}
/// `_update_data` before it asks for a forecast of either backend.
///
/// # Errors
///
/// No planes are configured.
pub fn check_planes(settings: &ModelInstance) -> Result<()> {
    if list(section(settings, "planes")?).is_empty() {
        let text = "Requested PV forecast, but no planes configured.";
        eos_log::error!(MODULE, "Configuration error: {text}");
        return Err(DataError::value(text));
    }
    Ok(())
}
/// The advice to use the local backend, on each update with the remote one.
pub fn warn_remote() {
    eos_log::warning!(
        MODULE,
        "[PVForecastAkkudoktor] Backend 'remote' uses the api.akkudoktor.net forecast service. \
         It is overloaded (HTTP 429/500) and rejects some orientations (HTTP 400). Set \
         `pvforecast.akkudoktor.backend` to 'local' (the default) to compute the forecast \
         inside EOS."
    );
}
/// _validate_data, with field locations and messages from model_validate_json.
pub fn parse(body: &[u8]) -> Result<Value> {
    validate(&schema(), body, true)
        .inspect_err(|e| eos_log::error!(MODULE, "Akkudoktor schema change: {}", e.message))
}
/// _url for a single plane, including optional horizon and the API azimuth convention.
pub fn plane_url(i: &AkkudoktorInputs<'_>, plane: &Value) -> Result<String> {
    let lat = i.site.latitude.ok_or_else(|| {
        DataError::type_error("float() argument must be a string or a real number, not 'NoneType'")
    })?;
    let required = |key| {
        number(field(plane, key)).ok_or_else(|| {
            let text = format!("{ID} is missing plane {key} configuration");
            eos_log::error!(MODULE, "{text}");
            DataError::value(text)
        })
    };
    let mut params = vec![
        (
            "lat",
            ParamValue::Float(py::round_digits(lat + (i.latitude_offset)(), 6)),
        ),
        (
            "lon",
            i.site.longitude.map_or(ParamValue::None, ParamValue::Float),
        ),
        ("power", (required("peakpower")? * 1000.).into()),
        ("azimuth", (required("surface_azimuth")? - 180.).into()),
        ("tilt", required("surface_tilt")?.into()),
        ("timecycle", "hourly".into()),
        ("cellCoEff", (-0.36).into()),
        ("albedo", 0.25.into()),
        (
            "timezone",
            i.site.zone.map_or(ParamValue::None, ParamValue::from),
        ),
        ("powerInverter", required("inverter_paco")?.into()),
    ];
    let horizon = list(field(plane, "userhorizon"));
    if horizon.len() > 4096 {
        return Err(limit());
    }
    if !horizon.is_empty() {
        let values = horizon
            .iter()
            .map(|v| {
                let h = power(v)?;
                if h.is_nan() {
                    return Err(DataError::value("cannot convert float NaN to integer"));
                }
                if h.is_infinite() {
                    return Err(DataError::new(
                        "OverflowError",
                        "cannot convert float infinity to integer",
                    ));
                }
                Ok(py::round(h).map_or_else(|| format!("{h:.0}"), |n| n.to_string()))
            })
            .collect::<Result<Vec<_>>>()?;
        params.push(("horizont", values.join(",").into()));
    }
    params.push(("hourly", "relativehumidity_2m,windspeed_10m".into()));
    let args = Arguments {
        params: Some(Params::pairs(params)),
        ..Default::default()
    };
    Ok(
        eos_requests::prepare_request("GET", "https://api.akkudoktor.net/forecast", &args)
            .map_err(http_error)?
            .url,
    )
}
fn index_error() -> DataError {
    DataError::new("IndexError", "list index out of range")
}
/// First answer contributes all planes. Later answers contribute their first plane.
pub fn forecast(i: &AkkudoktorInputs<'_>, t: &dyn Transport) -> Result<Value> {
    let planes = i.site.planes()?;
    if text(section(i.site.settings, "akkudoktor")?, "backend") == "local" {
        return Err(DataError::not_implemented(
            "Use the local Akkudoktor provider",
        ));
    }
    let mut total = None;
    let mut combined = vec![];
    let mut row_count = 0;
    for plane in planes {
        let headers = [
            ("Accept", "application/json"),
            ("Cache-Control", "no-cache"),
            ("Pragma", "no-cache"),
        ];
        let arguments = Arguments {
            headers: Some(
                headers
                    .map(|(name, value)| (name.into(), Some(value.into())))
                    .into(),
            ),
            timeout: Timeout::both(Seconds::Int(10)),
            ..Arguments::default()
        };
        let response =
            eos_requests::get(t, &plane_url(i, plane)?, &arguments).map_err(http_error)?;
        for (name, value) in [
            ("URL", response.request.url.clone()),
            ("Headers", response.request.headers.repr()),
            ("Status", response.status_code.to_string()),
            ("Response headers", response.headers.repr()),
        ] {
            eos_log::info!(MODULE, "[PVForecastAkkudoktor] {name}: {value}");
        }
        response.raise_for_status().map_err(http_error)?;
        check_body(&response.content)?;
        let Value::Model(mut model) = parse(&response.content)? else {
            return Err(limit());
        };
        let values = list(section(&model, "values")?);
        if values
            .iter()
            .flat_map(list)
            .any(|row| text(row, "datetime").len() > 256)
        {
            return Err(limit());
        }
        if total.is_none() {
            if values.len() > 64 {
                return Err(limit());
            }
            row_count = values.iter().map(|p| list(p).len()).sum::<usize>();
            combined.extend_from_slice(values);
            model.set_dict("values", Value::None);
            total = Some(model);
        } else {
            let first = values.first().ok_or_else(index_error)?;
            row_count += list(first).len();
            combined.push(first.clone());
        }
        if row_count > 32768 {
            return Err(limit());
        }
    }
    let mut model = total.ok_or_else(index_error)?;
    model.set_dict("values", Value::List(combined));
    Ok(Value::Model(model))
}
/// Combine the hourly powers in plane order, with weather only from the first plane.
pub fn powers(rows: &[&Value]) -> Result<(f64, f64)> {
    if rows.len() > 128 {
        return Err(limit());
    }
    let sum = |k| -> Result<f64> {
        Ok(py::sum(
            &rows
                .iter()
                .map(|row| power(field(row, k)))
                .collect::<Result<Vec<_>>>()?,
        ))
    };
    Ok((sum("dcPower")?, sum("power")?))
}
// WAITING (eos-data provider)
/// Refresh the remote forecast.
pub fn update(
    seq: &mut DataSequence,
    i: &AkkudoktorInputs<'_>,
    t: &dyn Transport,
) -> Result<DateTime> {
    check_planes(i.site.settings)?;
    warn_remote();
    let data = forecast(i, t)?;
    apply(seq, i, &data)?;
    datetime(Input::None, i.site.zone)
}

/// Check the horizon, then zip by row position as the remote provider does.
pub fn apply(seq: &mut DataSequence, i: &AkkudoktorInputs<'_>, data: &Value) -> Result<()> {
    let zone = i.site.zone;
    let answer = text(field(data, "meta"), "timezone");
    if zone != Some(answer) {
        return Err(schema_change(format!(
            "Configured timezone '{}' does not match Akkudoktor timezone '{answer}'.",
            zone.unwrap_or("None")
        )));
    }
    let day = i.start.start_of("day")?;
    let count = i.hours;
    let horizon = hours(&day, count.checked_sub(1).ok_or_else(limit)?)?;
    let planes = list(field(data, "values"));
    if planes.len() > 128 {
        return Err(limit());
    }
    let mut len = None;
    for (idx, plane) in planes.iter().enumerate() {
        let values = list(plane);
        let last = values.last().ok_or_else(index_error)?;
        let dt = date(field(last, "datetime"), zone)?;
        if compare_datetimes(&dt, &horizon, &Input::None)?.lt() {
            return Err(schema_change(format!(
                "The forecast must cover at least the `{}` prediction horizon, but only data up to `{}` is given in forecast data for plane `{idx}`.",
                horizon.str()?,
                dt.str()?
            )));
        }
        if (values.len() as i64) < count {
            return Err(schema_change(format!(
                "The forecast must cover at least `{count}` hours, but only `{}` data sets are given in forecast data for plane `{idx}`.",
                values.len()
            )));
        }
        len = Some(values.len().min(len.unwrap_or(usize::MAX)));
    }
    let len = len.unwrap_or(0);
    if len > MAX_ROWS {
        return Err(limit());
    }
    let mut slots = Vec::with_capacity(len);
    for idx in 0..len {
        let rows: Vec<_> = planes.iter().map(|p| &list(p)[idx]).collect();
        let first = rows[0];
        let dt = date(field(first, "datetime"), zone)?;
        if compare_datetimes(&dt, &day, &Input::None)?.lt() {
            continue;
        }
        let (dc, ac) = powers(&rows)?;
        slots.push((
            dt,
            vec![
                (DC.into(), dc.into()),
                (AC.into(), ac.into()),
                (WIND.into(), field(first, "windspeed_10m").clone()),
                (TEMP.into(), field(first, "temperature").clone()),
            ],
        ));
    }
    records::replace_forecast(seq, slots)?;
    let hours = seq.db_count_records()?;
    if (hours as i64) < count {
        return Err(DataError::value(format!(
            "The forecast must cover at least {count} hours, but only {} hours starting from {} were predicted.\n{}",
            hours,
            i.start.str()?,
            data.str()
        )));
    }
    Ok(())
}
/// report_ac_power_and_measurement, retaining zero measurements and missing fields.
pub fn report_ac_power_and_measurement(seq: &mut DataSequence) -> Result<String> {
    let class = seq.record_class().clone();
    let mut lines = vec![];
    seq.visit_records(Bound::Start, Bound::End, |record| {
        let time = record
            .date_time()
            .map(|dt| dt.str())
            .transpose()?
            .unwrap_or_else(|| "None".into());
        let fmt = |k| {
            number(&class.get_or_none(record, k)).map_or_else(
                || "N/A".into(),
                |x| pystr::float_repr(py::round_digits(x, 2)),
            )
        };
        lines.push(format!(
            "Date&Time: {time}, DC: {}, AC: {}, AC sampled: {}, AC any: {}",
            fmt(DC),
            fmt(AC),
            fmt(MEASURED),
            fmt(ANY)
        ));
        Ok(())
    })?;
    Ok(lines.join("\n"))
}
