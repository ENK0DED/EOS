//! `server/eos.py:fastapi_strompreis`, `fastapi_gesamtlast{,_simple}` and `fastapi_pvforecast`.

use super::{
    DefaultArg, State, data_problem, internal, object, parameter, query::interval, response,
};
use eos_config::base::attr;
use eos_coremodel::pydantic::pydantic_base_model;
use eos_data::{DataError, Result as DataResult, sequence::SeriesQuery, timestamp::now};
use eos_http::{
    app::HandlerResult,
    eosroutes::RouteRow,
    params::Signature,
    problem::{HttpException, Raised},
    request::Request,
};
use eos_measurement::energy::hourly_energy_to_meter_readings;
use eos_pydantic::{
    schema::{Field, Type},
    value::Value,
};
use eos_pydantic_time::value::to_input;
use eos_time::{
    datetime::{DateTime, Units},
    datetimeutil::{Formatted, Input, to_datetime},
    pystr,
    timedelta::Num,
};

const METER: &str = "gesamtlast_emr";

fn load(provider: &str, kwh: Value) -> Value {
    object([
        ("provider", provider.into()),
        (
            "loadakkudoktor",
            object([("loadakkudoktor_year_energy_kwh", kwh)]),
        ),
    ])
}

fn merge(state: &mut State<'_>, settings: Value) -> Result<(), Raised> {
    let validated = state
        .config
        .scoped(|| {
            eos_pydantic::model::model_validate(
                &state.config.classes().settings_eos.model,
                &settings,
                None,
            )
        })
        .map_err(internal)?;
    state.config.merge_settings(&validated).map_err(internal)
}

fn hour(row: &Value) -> DataResult<(DateTime, f64)> {
    let time = attr(row, "time").ok_or_else(|| DataError::key("time"))?;
    let time = to_input(time).ok_or_else(|| DataError::type_error("Invalid time"))?;
    let Formatted::Value(dt) = to_datetime(&time, &Input::None, &Input::None, false, false)? else {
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
    Ok((dt, energy))
}

fn adjusted_load(row: &RouteRow, request: &Request, state: &mut State<'_>) -> Result<(), Raised> {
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
    let field = |key| attr(body, key).ok_or_else(|| internal(()));
    let Value::Dict(settings) = object([
        ("prediction", object([("hours", field("hours")?.clone())])),
        (
            "load",
            load("LoadAkkudoktorAdjusted", field("year_energy")?.clone()),
        ),
        (
            "measurement",
            object([("load_emr_keys", Value::List(vec![METER.into()]))]),
        ),
    ]) else {
        return Err(internal(()));
    };
    state
        .config
        .merge_settings_from_dict(&settings)
        .map_err(internal)?;
    state
        .runtime
        .refresh_measurement(state.config, state.measurement)
        .map_err(internal)?;
    // The reference replaces the previous meter even if an individual row later fails.
    state
        .measurement
        .sequence
        .key_delete_by_datetime(METER, None, None)
        .map_err(internal)?;
    let Value::List(rows) = field("measured_data")? else {
        return Err(internal(()));
    };
    let hours = rows
        .iter()
        .map(hour)
        .collect::<DataResult<Vec<_>>>()
        .map_err(|e| data_problem("Total load prediction failed", e))?;
    let (dates, values) = hourly_energy_to_meter_readings(&hours).map_err(internal)?;
    let values: Vec<_> = values.into_iter().map(Value::Float).collect();
    state
        .measurement
        .sequence
        .key_from_lists(METER, &dates, &values)
        .map_err(internal)
}

fn hourly_query() -> DataResult<SeriesQuery> {
    // Legacy routes deliberately use the process-local date and two calendar days.
    let start = now()?.start_of("day")?;
    let end = start.add(&Units {
        days: Num::Int(2),
        ..Default::default()
    })?;
    Ok(SeriesQuery {
        start: Some(start),
        end: Some(end),
        interval: Some(interval("1 hour")?),
        fill_method: Some("ffill".into()),
        resample_method: "interval_mean".into(),
        ..Default::default()
    })
}

pub(super) fn forecast(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    match row.2 {
        "fastapi_gesamtlast" => adjusted_load(row, request, state)?,
        "fastapi_gesamtlast_simple" => {
            let args = Signature::new(row.1)
                .param(parameter("year_energy", Type::Float, DefaultArg::Required)?)
                .solve(request)?;
            let Some(Value::Float(wh)) = args.get("year_energy") else {
                return Err(internal(()));
            };
            merge(
                state,
                object([("load", load("LoadAkkudoktor", Value::Float(wh / 1000.0)))]),
            )?;
        }
        "fastapi_strompreis" => merge(
            state,
            object([(
                "elecprice",
                object([("provider", "ElecPriceAkkudoktor".into())]),
            )]),
        )?,
        "fastapi_pvforecast" => merge(
            state,
            object([(
                "pvforecast",
                object([("provider", "PVForecastAkkudoktor".into())]),
            )]),
        )?,
        _ => return Err(internal(())),
    }
    let pv = row.2 == "fastapi_pvforecast";
    let simple = row.2 == "fastapi_gesamtlast_simple";
    state
        .runtime
        .update(
            state.config,
            state.measurement,
            state.prediction,
            false,
            true,
        )
        .map_err(|e| {
            if pv || simple {
                Raised::from(HttpException::new(
                    404,
                    &format!("Can not update predictions: {}", e.py_str()),
                ))
            } else {
                internal(e)
            }
        })?;
    let query = hourly_query().map_err(internal)?;
    let mut forecast = |key| {
        state.prediction.key_to_array(state.config, key, &query)
            .map(|a| Value::List(a.to_values()))
            .map_err(|e| {
                let message = e.py_str();
                let detail = if pv {
                    format!("Can not get the PV forecast: {message}. Did you configure the PV forecast provider?")
                } else if simple {
                    format!("Can not get the total load forecast: {message}.\nDid you configure the load forecast provider?")
                } else {
                    return internal(e);
                };
                HttpException::new(404,&detail).into()
            })
    };
    if pv {
        let power = forecast("pvforecast_ac_power")?;
        let temperature = forecast("pvforecastakkudoktor_temp_air")?;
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
            object([("temperature", temperature), ("pvpower", power)]),
        )
    } else {
        let key = if row.2 == "fastapi_strompreis" {
            "elecprice_marketprice_wh"
        } else {
            "loadforecast_power_w"
        };
        response(row, Type::list(Type::Float), forecast(key)?)
    }
}
