//! server/rest/pvakkuadaptrest.py. All four routes share the provider's archive.
use crate::{Archive, adaptive::Keys};
use eos_config::config::ConfigEos;
use eos_data::{
    quality::{MeasurementSample, SampleStatus, measurement_sample},
    timestamp::instant_us,
};
use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::RouteRow,
    params::{Arguments, Default as ParamDefault, Location, Param, Signature},
    problem::{HttpException, Raised},
    request::Request,
    response::Response,
};
use eos_pvadapt::{
    store::Sample,
    time::{DAY, Zone, milliseconds},
};
use eos_pydantic::{
    schema::{Meta, Type},
    value::{Dict, Value},
};
use eos_time::context::now_us;
use serde_json::Value as Json;

/// Services borrowed for a single adaptive PV request.
pub struct State<'a> {
    /// Live validated settings, including the current output directory.
    pub config: &'a ConfigEos,
    /// Handle returned by the prediction registration.
    pub archive: &'a Archive,
}

fn internal<T>(_: T) -> Raised {
    Raised::other("RuntimeError", "Adaptive PV archive unavailable")
}

fn query(name: &str, default: i64, min: i64, max: Option<i64>) -> Result<Param, Raised> {
    let mut bounds = vec![Meta::Ge(min.into())];
    if let Some(max) = max {
        bounds.push(Meta::Le(max.into()));
    }
    Param::new(
        Location::Query,
        name,
        &Type::annotated(Type::Int, bounds),
        ParamDefault::Value(default.into()),
    )
    .map_err(internal)
}

fn arguments(row: &RouteRow, request: &Request) -> Result<Arguments, Raised> {
    let signature = Signature::new(row.1);
    match row.2 {
        "samples" => signature.body(
            Param::new(
                Location::Query,
                "values",
                &Type::annotated(
                    Type::list(Type::Model(measurement_sample().clone())),
                    vec![Meta::MaxLen(10_000)],
                ),
                ParamDefault::Required,
            )
            .map_err(internal)?,
        ),
        "comparisons" => signature
            .param(query("days", 2, 1, Some(30))?)
            .param(query("limit", 2000, 1, Some(20_000))?)
            .param(query("since_ms", 0, 0, None)?),
        "status" | "latest" => signature,
        _ => return Err(HttpException::new(404, "Not Found").into()),
    }
    .solve(request)
}

fn samples(config: &ConfigEos, args: &Arguments) -> Result<Vec<Sample>, Raised> {
    let Some(Value::List(values)) = args.get("values") else {
        return Err(internal(()));
    };
    let keys = Keys::new(config).map_err(internal)?;
    let rows = values
        .iter()
        .map(|value| {
            let v = MeasurementSample::from_instance(value).map_err(internal)?;
            let quality = match v.quality.status {
                SampleStatus::Measured => "measured",
                SampleStatus::Estimated => "estimated",
                SampleStatus::Invalid => "invalid",
                SampleStatus::Unavailable => "unavailable",
            };
            Ok(Sample {
                key: v.key,
                time: instant_us(&v.date_time).map_err(internal)?,
                value: v.value,
                quality: quality.into(),
            })
        })
        .collect::<Result<Vec<_>, Raised>>()?;
    if rows.iter().any(|r| !keys.allowed.contains(r.key.as_str())) {
        return Err(HttpException::new(
            422,
            "Measurement key is not assigned to an adaptive PV string.",
        )
        .into());
    }
    if rows.iter().any(|r| r.value.is_some_and(|x| x < 0.)) {
        return Err(HttpException::new(422, "PV production must not be negative.").into());
    }
    if rows
        .iter()
        .any(|r| keys.flags.contains(r.key.as_str()) && r.value.is_some_and(|x| x != 0. && x != 1.))
    {
        return Err(HttpException::new(
            422,
            "Curtailment flags must be 0 (unrestricted), 1 (curtailed), or null.",
        )
        .into());
    }
    Ok(rows)
}

fn initializing() -> Reply {
    Reply::Content(Value::Dict(Dict::from_str_pairs(vec![
        ("state".into(), "initializing".into()),
        ("state_code".into(), 0_i64.into()),
        ("training_days".into(), 0_i64.into()),
        ("trained_leads".into(), 0_i64.into()),
        (
            "message".into(),
            "Noch keine adaptive Prognose ausgegeben.".into(),
        ),
        ("metrics".into(), Value::List(vec![])),
    ])))
}

/// Serve status, raw samples, issued comparisons and the latest complete curve.
pub fn handle(row: &RouteRow, request: Request, state: &mut State<'_>) -> HandlerResult {
    let args = arguments(row, &request)?;
    let batch = (row.2 == "samples")
        .then(|| samples(state.config, &args))
        .transpose()?;
    let archive = state.archive.store(state.config).map_err(internal)?;
    let mut store = archive.try_borrow_mut().map_err(internal)?;
    if let Some(rows) = batch {
        let updated = store.import_samples(&rows, now_us()).map_err(|e| {
            if e.class == "ValueError" {
                Raised::from(HttpException::new(422, &e.message))
            } else {
                internal(e)
            }
        })?;
        return Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![(
            "updated".into(),
            (updated as i64).into(),
        )]))));
    }
    let body = if row.2 == "latest" {
        let timezone = state
            .config
            .get_nested_value("general/timezone")
            .map_err(internal)?;
        let zone = Zone::new(timezone.as_str_like().unwrap_or("UTC")).map_err(internal)?;
        let midnight = zone.normalize(now_us()).map_err(internal)?;
        Json::Array(store.latest(milliseconds(midnight)).map_err(internal)?)
    } else {
        let status = store.metadata("status", None).map_err(internal)?;
        if status.is_null() || status.as_object().is_some_and(|s| s.is_empty()) {
            return Ok(if row.2 == "status" {
                initializing()
            } else {
                Reply::Content(Value::List(vec![]))
            });
        }
        if row.2 == "status" {
            status
        } else {
            let signature = status["signature"].as_str().ok_or_else(|| internal(()))?;
            let integer = |name| match args.get(name) {
                Some(Value::Int(n)) => n.as_i64().ok_or_else(|| internal(())),
                _ => Err(internal(())),
            };
            let now = now_us();
            Json::Array(
                store
                    .comparisons(
                        signature,
                        milliseconds(now - integer("days")? * DAY),
                        milliseconds(now),
                        integer("limit")? as usize,
                        integer("since_ms")?,
                    )
                    .map_err(internal)?,
            )
        }
    };
    // These are already validated JSON archive records. Avoid constructing a
    // second in-memory object graph for exports of up to 20,000 snapshots.
    Ok(Reply::Response(Response::json_bytes(
        200,
        serde_json::to_vec(&body).map_err(internal)?,
        &[],
    )))
}
