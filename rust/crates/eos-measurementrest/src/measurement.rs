//! Typed measurement samples, energy and battery capacity in server/rest/measurement.py.

use eos_config::config::ConfigEos;
use eos_data::batterycapacity::{
    Battery, Parameters, battery_capacity_estimate, battery_capacity_request,
};
use eos_data::quality::{MeasurementSample, measurement_sample};
use eos_data::{DataError, Result};
use eos_devsettings::batterysettings::BatteryDevice;
use eos_http::app::{HandlerResult, Reply};
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Default, Location, Param, Signature};
use eos_http::problem::{EosProblem, Raised};
use eos_http::request::Request;
use eos_measurement::energy::EnergyInterval;
use eos_pydantic::schema::{Meta, Type};
use eos_pydantic::value::{Dict, ModelInstance, Value};
use eos_pydantic_time::aware_datetime;
use eos_pydantic_time::objects::{as_datetime, from_datetime};
use eos_time::datetime::DateTime;

use crate::{State, argument, defaulted, required, respond, schema_error, text};

const SAMPLE_LIMIT: usize = 10_000;

fn failure(title: &'static str) -> impl Fn(DataError) -> Raised {
    move |error| {
        if error.is_value_error() || error.class == "NotSupported" {
            EosProblem::new(422, title, &error.py_str()).into()
        } else {
            Raised::other(&error.class, &error.py_str())
        }
    }
}

fn battery<'a>(config: &'a ConfigEos, id: &str) -> Option<&'a ModelInstance> {
    let Value::Model(devices) = config.section("devices")? else {
        return None;
    };
    let Value::Dict(batteries) = devices.get("batteries")? else {
        return None;
    };
    let mut matching = batteries.iter().filter_map(|(_, value)| match value {
        Value::Model(model) if model.get("device_id").and_then(Value::as_str_like) == Some(id) => {
            Some(model.as_ref())
        }
        _ => None,
    });
    let device = matching.next()?;
    matching.next().is_none().then_some(device)
}

fn estimate(state: &mut State<'_>, id: &str, request: &Value) -> Result<Value> {
    let config = &mut *state.config;
    let estimate = config.scoped(|| {
        let Some(model) = battery(config, id) else {
            return state
                .measurement
                .estimate_battery_capacity(id, request, &[]);
        };
        let resolve = || {
            let device = BatteryDevice::new(model, config.sections().battery_profiles.clone())
                .map_err(|e| DataError::new(e.class_name(), e.message()))?;
            Parameters::resolve(&device)
        };
        let battery = Battery {
            device_id: id,
            settings: model
                .get("capacity_estimation")
                .filter(|v| !matches!(v, Value::None)),
            resolve: &resolve,
        };
        state
            .measurement
            .estimate_battery_capacity(id, request, &[battery])
    })?;
    if let Value::Model(model) = request
        && matches!(model.get("store_estimate"), Some(Value::Bool(true)))
    {
        if battery(config, id).is_none() {
            return Err(DataError::value(
                "Battery configuration changed during estimation; retry.",
            ));
        }
        config
            .set_nested_value(
                &format!("devices/batteries/{id}/capacity_estimate"),
                &estimate,
            )
            .map_err(DataError::from_model)?;
    }
    Ok(estimate)
}

fn strings(values: Vec<&str>) -> Value {
    Value::List(values.into_iter().map(Value::from).collect())
}

/// EnergyInterval is a dataclass. Preserve its field order and the full support
/// ranges, including partial coverage and missing energy.
fn intervals(values: Vec<EnergyInterval>) -> Value {
    Value::List(
        values
            .into_iter()
            .map(|slot| {
                let ranges = slot
                    .coverage_ranges
                    .into_iter()
                    .map(|(a, b)| Value::Tuple(vec![from_datetime(a), from_datetime(b)]))
                    .collect();
                Value::Dict(Dict::from_str_pairs(vec![
                    ("start".into(), from_datetime(slot.start)),
                    ("end".into(), from_datetime(slot.end)),
                    (
                        "energy_wh".into(),
                        slot.energy_wh.map_or(Value::None, Value::Float),
                    ),
                    (
                        "observed_energy_wh".into(),
                        slot.observed_energy_wh.map_or(Value::None, Value::Float),
                    ),
                    (
                        "coverage_seconds".into(),
                        Value::Float(slot.coverage_seconds),
                    ),
                    (
                        "coverage_status".into(),
                        Value::from(slot.coverage_status.as_str()),
                    ),
                    ("methods".into(), strings(slot.methods)),
                    ("flags".into(), strings(slot.flags)),
                    ("coverage_ranges".into(), Value::List(ranges)),
                ]))
            })
            .collect(),
    )
}

fn date<'a>(args: &'a Arguments, name: &str) -> std::result::Result<&'a DateTime, Raised> {
    as_datetime(argument(args, name)?)
        .ok_or_else(|| Raised::other("TypeError", "Expected an aware datetime"))
}

fn read(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let mut sig = Signature::new(row.1);
    if row.2 != "get_household" {
        sig = sig.param(required("key", Type::Str)?);
    }
    sig = sig
        .param(required("start", aware_datetime())?)
        .param(required("end", aware_datetime())?);
    if row.2 != "get_samples" {
        sig = sig.param(defaulted(
            "interval_seconds",
            Type::annotated(Type::Int, vec![Meta::Gt(0.into())]),
            900,
        )?);
    }
    let args = sig.solve(request)?;
    let (start, end) = (date(&args, "start")?, date(&args, "end")?);
    if row.2 == "get_samples" {
        let samples = state
            .measurement
            .get_samples(text(&args, "key")?, start, end, SAMPLE_LIMIT as i64)
            .map_err(failure("Measurement sample retrieval failed"))?;
        let content = samples
            .iter()
            .map(MeasurementSample::to_instance)
            .collect::<std::result::Result<Vec<_>, _>>()
            .map_err(|e| Raised::other("ValidationError", &e.to_string()))?;
        return respond(
            row,
            Value::List(content),
            Type::list(Type::Model(measurement_sample().clone())),
        );
    }
    let Value::Int(seconds) = argument(&args, "interval_seconds")? else {
        return Err(Raised::other("TypeError", "Expected integer interval"));
    };
    // A positive step larger than i64 covers the entire bounded query in one slot.
    let seconds = seconds.as_i64().unwrap_or(i64::MAX);
    let value = if row.2 == "get_household" {
        let groups = state
            .measurement
            .household_intervals(start, end, seconds)
            .map_err(failure("Household energy retrieval failed"))?;
        Value::Dict(Dict::from_str_pairs(
            groups
                .into_iter()
                .map(|(name, slots)| (name.into(), intervals(slots)))
                .collect(),
        ))
    } else {
        intervals(
            state
                .measurement
                .energy_intervals(text(&args, "key")?, start, end, seconds)
                .map_err(failure("Measurement energy retrieval failed"))?,
        )
    };
    respond(row, value, Type::Any)
}

pub(super) fn handle(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let sig = Signature::new(row.1);
    match row.2 {
        "post_battery_capacity" => {
            let args = sig
                .param(
                    Param::new(Location::Path, "battery_id", &Type::Str, Default::Required)
                        .map_err(schema_error)?,
                )
                .body(required(
                    "request",
                    Type::Model(battery_capacity_request().clone()),
                )?)
                .solve(request)?;
            let estimate = estimate(
                state,
                text(&args, "battery_id")?,
                argument(&args, "request")?,
            )
            .map_err(failure("Battery capacity estimation failed"))?;
            respond(
                row,
                estimate,
                Type::Model(battery_capacity_estimate().clone()),
            )
        }
        "put_samples" => {
            let ty = Type::annotated(
                Type::list(Type::Model(measurement_sample().clone())),
                vec![Meta::MaxLen(SAMPLE_LIMIT)],
            );
            let args = sig.body(required("samples", ty)?).solve(request)?;
            let failure = failure("Measurement sample merge failed");
            let Value::List(items) = argument(&args, "samples")? else {
                return Err(Raised::other("TypeError", "Expected samples"));
            };
            let samples = items
                .iter()
                .map(MeasurementSample::from_instance)
                .collect::<std::result::Result<Vec<_>, _>>()
                .map_err(|e| failure(DataError::value(e.to_string())))?;
            state
                .measurement
                .import_samples(&samples)
                .map_err(&failure)?;
            Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![(
                "updated".into(),
                Value::from(samples.len() as i64),
            )]))))
        }
        "get_samples" | "get_energy" | "get_household" => read(row, request, state),
        _ => Err(Raised::other("RuntimeError", "Unknown measurement route")),
    }
}
