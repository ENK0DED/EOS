//! `server/eos.py:fastapi_strompreis`, `fastapi_gesamtlast{,_simple}` and `fastapi_pvforecast`.
//!
//! The deprecated endpoints answer from their own provider or, for the load, from the request
//! alone. They change neither the configuration nor the other forecasts.

use super::{
    DefaultArg, State, internal, is_update_error, location_timezone, object, parameter, problem,
    query::interval, response,
};
use eos_config::base::attr;
use eos_coremodel::pydantic::pydantic_base_model;
use eos_data::{DataError, Result as DataResult, sequence::SeriesQuery, timestamp::datetime_in};
use eos_http::{
    app::HandlerResult, eosroutes::RouteRow, params::Signature, problem::Raised, request::Request,
};
use eos_loadfeed::legacyload::legacy_load_forecast;
use eos_measurement::energy::hourly_energy_to_meter_readings;
use eos_pricefeed::elecpriceabc::KEYS;
use eos_pydantic::{
    schema::{Field, Type},
    value::Value,
};
use eos_pydantic_time::value::to_input;
use eos_time::{
    context::now_us,
    datetime::{DateTime, Units},
    datetimeutil::{Formatted, Input, to_datetime},
    pystr,
    timedelta::Num,
};

/// Measurement key of the energy meter readings made from the data of `/gesamtlast`.
const METER: &str = "gesamtlast_emr";
const LOAD_TITLE: &str = "Total load prediction failed";

/// Now, and the start and the end of the 48 hours the endpoints provide, also if the clock is
/// changed (`_today_and_tomorrow`).
fn today_and_tomorrow(zone: &str) -> DataResult<(DateTime, DateTime, DateTime)> {
    let now = datetime_in(now_us(), zone)?;
    let start = now.start_of("day")?;
    let end = start.add(&Units {
        hours: Num::Int(48),
        ..Default::default()
    })?;
    Ok((now, start, end))
}

/// Update a provider, whatever provider is configured (`_updated_provider`). If the update
/// fails, the provider keeps its former data. The EMS logs the failure.
fn update(state: &mut State<'_>, id: &str) -> Result<(), Raised> {
    state
        .runtime
        .update_provider(
            state.config,
            state.measurement,
            state.prediction,
            id,
            true,
            true,
        )
        .or_else(|e| {
            if is_update_error(&e) {
                Ok(())
            } else {
                Err(internal(e))
            }
        })
}

/// The values of a provider for today and tomorrow, `None` and NaN for missing ones.
fn read(
    state: &mut State<'_>,
    id: &str,
    key: &str,
    step: &str,
    [start, end]: [&DateTime; 2],
) -> DataResult<Vec<Value>> {
    let query = SeriesQuery {
        start: Some(start.clone()),
        end: Some(end.clone()),
        interval: Some(interval(step)?),
        fill_method: Some("ffill".into()),
        resample_method: "interval_mean".into(),
        ..Default::default()
    };
    let provider = state.prediction.provider_by_id(id)?;
    Ok(provider.sequence.key_to_array(key, &query)?.to_values())
}

/// The mean without missing values, with the Kahan compensation of pandas (`group_mean`).
fn mean(values: &[f64]) -> f64 {
    let (mut sum, mut compensation, mut count) = (0.0, 0.0, 0.0);
    for value in values.iter().filter(|v| !v.is_nan()) {
        let y = value - compensation;
        let t = sum + y;
        compensation = t - sum - y;
        sum = t;
        count += 1.0;
    }
    if count > 0.0 { sum / count } else { f64::NAN }
}

/// `_prices_with_fixed_fees`: hourly prices with the fees of the configured schedule. The
/// stored fees, and the stored prices that include them, only cover the prediction horizon.
fn prices_with_fixed_fees(
    state: &mut State<'_>,
    id: &str,
    [start, end]: [&DateTime; 2],
) -> DataResult<Vec<Value>> {
    // Fees may change within an hour.
    const STEP: &str = "15 minutes";
    let prices = read(state, id, KEYS.raw, STEP, [start, end])?;
    let step = interval(STEP)?;
    let fees = |key, scale| -> DataResult<Vec<f64>> {
        let windows = eos_prediction::fixed_schedule(state.config, "elecfee", key, Some(48))?;
        let mut values = windows
            .to_array(start, end, &step, false, "context", true)
            .map_err(|e| DataError::runtime(e.to_string()))?;
        // As in the predictions, the former fee stays in a window without a value.
        let mut former = 0.0;
        for value in &mut values {
            *value /= scale;
            if value.is_nan() {
                *value = former;
            }
            former = *value;
        }
        Ok(values)
    };
    let amounts = fees("consumption_amt_kwh", 1000.0)?;
    let percentages = fees("consumption_percent_amt", 1.0)?;
    let gross: Vec<f64> = prices
        .iter()
        .zip(amounts.iter().zip(&percentages))
        .map(|(price, (amount, percent))| match price {
            Value::Float(price) => (KEYS.compute_gross)(*price, &[*amount, *percent]),
            _ => f64::NAN,
        })
        .collect();
    Ok(gross.chunks(4).map(|hour| mean(hour).into()).collect())
}

fn prices(state: &mut State<'_>) -> Result<Value, Raised> {
    const ID: &str = "ElecPriceAkkudoktor";
    let selected = state
        .config
        .get_nested_value("elecfee/provider")
        .map_err(internal)?;
    // The provider adds the stored fees to the prices, so the configured ones are needed first.
    if let Some(fees) = selected.as_str_like() {
        update(state, fees)?;
    }
    update(state, ID)?;
    let zone = location_timezone(state.config)?;
    let (_, start, end) = today_and_tomorrow(&zone).map_err(internal)?;
    let values = if selected.as_str_like() == Some("ElecFeeFixed") {
        prices_with_fixed_fees(state, ID, [&start, &end])
    } else {
        read(state, ID, KEYS.gross, "1 hour", [&start, &end])
    }
    .map_err(internal)?;
    if values.iter().any(eos_data::sequence::is_na) {
        return Err(problem(
            503,
            "Electricity price prediction failed",
            "EOS has no electricity price for today and tomorrow. \
             Check the electricity price configuration and the EOS log.",
        ));
    }
    Ok(Value::List(values))
}

/// Start, in the time zone of the location, and energy \[kWh\] of a measured hour.
fn hour(row: &Value, zone: &str) -> DataResult<(DateTime, f64)> {
    let time = attr(row, "time").ok_or_else(|| DataError::key("time"))?;
    let time = to_input(time).ok_or_else(|| DataError::type_error("Invalid time"))?;
    let zone = Input::Str(zone.to_owned());
    let Formatted::Value(dt) = to_datetime(&time, &Input::None, &zone, false, false)? else {
        return Err(DataError::runtime("Expected a date"));
    };
    let energy = match attr(row, "Last").ok_or_else(|| DataError::key("Last"))? {
        Value::Float(value) => *value,
        Value::Int(value) => value
            .to_f64()
            .ok_or_else(|| DataError::new("OverflowError", "int too large to convert to float"))?,
        Value::Bool(value) => f64::from(*value),
        Value::Str(value) => pystr::float(value)?,
        value => {
            return Err(DataError::type_error(format!(
                "float() argument must be a string or a real number, not '{}'",
                value.type_name()
            )));
        }
    };
    if !energy.is_finite() {
        return Err(DataError::value(format!(
            "'Last' at {} is not a finite number.",
            dt.str()?
        )));
    }
    Ok((dt, energy))
}

/// `year_energy` \[kWh\] and the measured hours of a `/gesamtlast` request.
fn measured_load(
    row: &RouteRow,
    request: &Request,
    state: &mut State<'_>,
    zone: &str,
) -> Result<(f64, Vec<(DateTime, f64)>), Raised> {
    let model = pydantic_base_model("GesamtlastRequest")
        .field("year_energy", Type::Float, Field::required())
        .field(
            "measured_data",
            Type::list(Type::dict(Type::Str, Type::Any)),
            Field::required(),
        )
        .field("hours", Type::Int, Field::required())
        .build();
    let args = Signature::new(row.1)
        .body(parameter(
            "request",
            Type::Model(model),
            DefaultArg::Required,
        )?)
        .solve(request)?;
    let body = args.get("request").ok_or_else(|| internal(()))?;
    let (Some(Value::Float(energy)), Some(Value::List(rows))) =
        (attr(body, "year_energy"), attr(body, "measured_data"))
    else {
        return Err(internal(()));
    };
    let hours = rows
        .iter()
        .map(|row| hour(row, zone))
        .collect::<DataResult<Vec<_>>>()
        .map_err(|e| {
            if e.is_key_error() || e.is_type_error() || e.is_value_error() {
                problem(400, LOAD_TITLE, &e.py_str())
            } else {
                internal(e)
            }
        })?;
    // A configuration may use the measurements of this endpoint for its own load forecast.
    let measurement = &mut state.measurement.sequence;
    if measurement.record_keys().iter().any(|key| key == METER) {
        let (dates, values) = hourly_energy_to_meter_readings(&hours).map_err(internal)?;
        let values: Vec<_> = values.into_iter().map(Value::Float).collect();
        measurement
            .key_delete_by_datetime(METER, None, None)
            .and_then(|_| measurement.key_from_lists(METER, &dates, &values))
            .map_err(internal)?;
    }
    Ok((*energy, hours))
}

fn load(row: &RouteRow, request: &Request, state: &mut State<'_>) -> Result<Value, Raised> {
    let zone = location_timezone(state.config)?;
    let (kwh, hours) = if row.2 == "fastapi_gesamtlast" {
        measured_load(row, request, state, &zone)?
    } else {
        let args = Signature::new(row.1)
            .param(parameter("year_energy", Type::Float, DefaultArg::Required)?)
            .solve(request)?;
        let Some(Value::Float(wh)) = args.get("year_energy") else {
            return Err(internal(()));
        };
        (wh / 1000.0, Vec::new())
    };
    let (now, start, end) = today_and_tomorrow(&zone).map_err(internal)?;
    let forecast = legacy_load_forecast(kwh, &start, &end, &now, &hours).map_err(internal)?;
    Ok(Value::List(
        forecast.into_iter().map(Value::Float).collect(),
    ))
}

fn solar(row: &RouteRow, state: &mut State<'_>) -> HandlerResult {
    const ID: &str = "PVForecastAkkudoktor";
    update(state, ID)?;
    let zone = location_timezone(state.config)?;
    let (_, start, end) = today_and_tomorrow(&zone).map_err(internal)?;
    let mut hourly = |key| read(state, ID, key, "1 hour", [&start, &end]).map_err(internal);
    let power = hourly("pvforecast_ac_power")?;
    if power.iter().any(|value| matches!(value, Value::None)) {
        return Err(problem(
            503,
            "PV forecast prediction failed",
            "EOS has no PV forecast for today and tomorrow. \
             Check the PV forecast configuration and the EOS log.",
        ));
    }
    let temperature = hourly("pvforecastakkudoktor_temp_air")?;
    let model = pydantic_base_model("ForecastResponse")
        .field(
            "temperature",
            Type::list(Type::optional(Type::Float)),
            Field::required(),
        )
        .field("pvpower", Type::list(Type::Float), Field::required())
        .build();
    response(
        row,
        Type::Model(model),
        object([
            ("temperature", Value::List(temperature)),
            ("pvpower", Value::List(power)),
        ]),
    )
}

pub(super) fn forecast(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let values = match row.2 {
        "fastapi_gesamtlast" | "fastapi_gesamtlast_simple" => load(row, request, state)?,
        "fastapi_strompreis" => prices(state)?,
        "fastapi_pvforecast" => return solar(row, state),
        _ => return Err(internal(())),
    };
    response(row, Type::list(Type::Float), values)
}
