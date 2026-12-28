//! Forecast HTTP operations of `server/eos.py`. The owning worker lends its live
//! registry and installation state for one request at a time.

mod legacy;
pub mod overview;
mod query;

use eos_config::{base::attr, config::ConfigEos};
use eos_coremodel::{pydantic, pyjson};
use eos_data::{
    DataError, Result as DataResult,
    import::{
        ImportOptions, datetime_data_model, datetime_dataframe_model, with_naive_input_timezone,
    },
    measurement::Measurement,
};
use eos_http::{
    app::{HandlerResult, Reply, ResponseModel},
    encode::render_reply,
    eosroutes::RouteRow,
    params::{Arguments, Default as DefaultArg, Location, Param, Signature},
    problem::{EosProblem, Raised},
    request::Request,
    response::Response,
};
use eos_prediction::Prediction;
use eos_pydantic::{
    adapter::TypeAdapter,
    schema::Type,
    serialize,
    value::{Dict, Value},
};
use eos_time::{datetime::DateTime, tz::TzArg};
use std::sync::Arc;

/// Operations that require the worker's EMS, adapters and shared cache.
pub trait Runtime {
    /// Resolve the lazy EMS slot start for range defaults and undated imports.
    fn start(&mut self, config: &ConfigEos) -> DataResult<DateTime>;

    /// Run the EMS in prediction mode with the worker's normal acquisition services. All
    /// providers are updated. A failed one gives a `PredictionUpdateError`, whose message
    /// goes to the client. The EMS logs the cause.
    fn update(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        prediction: &mut Prediction,
        force_enable: bool,
        force_update: bool,
    ) -> DataResult<()>;

    /// Update one provider, no other provider and no adapter. A failure is a
    /// `PredictionUpdateError` as in [`Self::update`].
    #[allow(
        clippy::too_many_arguments,
        reason = "the same inputs as a full update"
    )]
    fn update_provider(
        &mut self,
        config: &ConfigEos,
        measurement: &mut Measurement,
        prediction: &mut Prediction,
        id: &str,
        force_enable: bool,
        force_update: bool,
    ) -> DataResult<()>;

    /// The latest optimization for the overview, `None` before the first one.
    fn plan(&mut self, config: &ConfigEos) -> Option<overview::Plan> {
        let _ = config;
        None
    }

    /// The stored status of the adaptive PV forecast for the overview. Reading it must not
    /// create, change or download anything.
    fn pv_learning(&mut self, config: &ConfigEos) -> Option<Value> {
        let _ = config;
        None
    }

    /// The running and the next stored absence at `now` for the overview.
    fn absences(&mut self, config: &ConfigEos, now: &DateTime) -> Option<Value> {
        let _ = (config, now);
        None
    }
}

/// Worker-owned inputs to the prediction endpoints.
pub struct State<'a> {
    /// Live settings, also mutated by compatibility operations.
    pub config: &'a mut ConfigEos,
    /// Persistent measurement channels and meter history.
    pub measurement: &'a mut Measurement,
    /// All providers, including disabled ones.
    pub prediction: &'a mut Prediction,
    /// EMS and measurement wiring for this installation.
    pub runtime: &'a mut dyn Runtime,
    /// CEC module columns in database order.
    pub modules: fn() -> DataResult<&'static [String]>,
    /// CEC inverter columns in database order.
    pub inverters: fn() -> DataResult<&'static [String]>,
}

fn internal<T>(_: T) -> Raised {
    // Config and import failures can contain whole documents or provider credentials.
    Raised::other("RuntimeError", "Prediction operation failed")
}

fn problem(status: u16, title: &str, detail: &str) -> Raised {
    EosProblem::new(status, title, detail).into()
}

/// `PredictionUpdateError` of the EMS: its message is made for the client.
fn is_update_error(e: &DataError) -> bool {
    e.class == "PredictionUpdateError"
}

fn data_problem(title: &str, e: DataError) -> Raised {
    if e.is_key_error() {
        problem(404, title, &e.py_str())
    } else if e.is_type_error() || e.is_value_error() || e.class == "NotSupported" {
        problem(400, title, &e.py_str())
    } else {
        internal(e)
    }
}

/// `_location_timezone()`: the time zone of the location, UTC if it has none.
fn location_timezone(config: &ConfigEos) -> Result<String, Raised> {
    let zone = config
        .get_nested_value("general/timezone")
        .map_err(internal)?;
    Ok(zone.as_str_like().unwrap_or("UTC").to_owned())
}

fn parameter(name: &str, ty: Type, default: DefaultArg) -> Result<Param, Raised> {
    Param::new(Location::Query, name, &ty, default).map_err(internal)
}

fn optional(name: &str, ty: Type) -> Result<Param, Raised> {
    parameter(name, Type::optional(ty), DefaultArg::Value(Value::None))
}

fn text<'a>(args: &'a Arguments, key: &str) -> Option<&'a str> {
    args.get(key).and_then(Value::as_str_like)
}

fn flag(args: &Arguments, key: &str) -> bool {
    matches!(args.get(key), Some(Value::Bool(true)))
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        fields.into_iter().map(|(k, v)| (k.to_owned(), v)).collect(),
    ))
}

fn response(row: &RouteRow, ty: Type, content: Value) -> HandlerResult {
    let model = ResponseModel::Model(
        Arc::new(TypeAdapter::try_new(&ty).map_err(internal)?),
        Arc::new(ty),
    );
    render_reply(Reply::Content(content), &model, row.2).map(Reply::Response)
}

fn strings(row: &RouteRow, items: impl IntoIterator<Item = String>) -> HandlerResult {
    response(
        row,
        Type::list(Type::Str),
        Value::List(items.into_iter().map(Value::Str).collect()),
    )
}

fn empty() -> Reply {
    Reply::Response(Response::new(200, Vec::new(), None, &[]))
}

fn provider_param() -> Result<Param, Raised> {
    Param::new(
        Location::Path,
        "provider_id",
        &Type::Str,
        DefaultArg::Required,
    )
    .map_err(internal)
}

fn check_provider(state: &mut State<'_>, id: &str, title: &str) -> Result<(), Raised> {
    state
        .prediction
        .provider_by_id(id)
        .map(|_| ())
        .map_err(|_| problem(404, title, &format!("Provider '{id}' not found.")))
}

fn import(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    const TITLE: &str = "Prediction import failed";
    let zone = location_timezone(state.config)?;
    let signature = Signature::new(row.1)
        .param(provider_param()?)
        .param(optional("force_enable", Type::Bool)?)
        .body(optional(
            "data",
            Type::Union(vec![
                Type::Model(datetime_dataframe_model()),
                Type::Model(datetime_data_model()),
                Type::bare_dict(),
            ]),
        )?);
    // Times without an offset in the body are local times of the location.
    let args = with_naive_input_timezone(&zone, || signature.solve(request))?;
    let id = text(&args, "provider_id").ok_or_else(|| internal(()))?;
    check_provider(state, id, TITLE)?;
    if !flag(&args, "force_enable")
        && !state
            .prediction
            .enabled_provider_ids(state.config)
            .contains(&id)
    {
        return Err(problem(
            400,
            TITLE,
            &format!("Provider '{id}' not enabled."),
        ));
    }
    let body = args.get("data").unwrap_or(&Value::None);
    // Dataframe conversion searches the column list for each cell.
    if let Some(Value::Dict(rows)) = attr(body, "data")
        && rows
            .iter()
            .any(|(_, row)| matches!(row, Value::Dict(cols) if cols.len() > 4096))
    {
        return Err(problem(
            413,
            "Prediction input too large",
            "Too many dataframe columns.",
        ));
    }
    let json = match body {
        Value::Model(model) if pydantic::is_base_model(&model.class) => {
            pydantic::model_dump_json(body, &Default::default(), None).map_err(internal)?
        }
        Value::Model(_) => {
            serialize::model_dump_json(body, &Default::default(), None).map_err(internal)?
        }
        _ => pyjson::dumps(body, &Default::default()).map_err(internal)?,
    };
    if !eos_prediction::supports_import(id) {
        return Err(problem(
            400,
            TITLE,
            &format!("Provider '{id}' does not support data imports."),
        ));
    }
    // Explicitly dated lists and indexed frames do not initialize the lazy EMS
    // start. The model's root holds the normalized keys for a dated list.
    let dated = match body {
        Value::Model(model) if pydantic::is_base_model(&model.class) => {
            matches!(attr(body, "data"), Some(Value::Dict(rows)) if !rows.is_empty())
        }
        Value::Model(_) => attr(body, "root")
            .and_then(|root| attr(root, "start_datetime"))
            .is_some(),
        _ => attr(body, "start_datetime").is_some(),
    };
    let options = ImportOptions {
        ems_start: if dated || matches!(body, Value::None) {
            None
        } else {
            Some(state.runtime.start(state.config).map_err(internal)?)
        },
        replace_covered: true,
        ..Default::default()
    };
    let provider = state.prediction.provider_by_id(id).map_err(internal)?;
    eos_http::exchange::check_column(request, TITLE, |column| {
        provider
            .sequence
            .record_keys_writable()
            .iter()
            .any(|key| key == column)
    })?;
    provider
        .sequence
        .import_from_json(&json, &options)
        .map_err(|e| {
            if e.is_type_error()
                || e.is_value_error()
                || matches!(e.class.as_str(), "NotImplementedError" | "NotSupported")
            {
                // The message of a parser error repeats the whole data, its cause does not.
                problem(400, TITLE, e.cause.as_deref().unwrap_or(&e.py_str()))
            } else {
                internal(e)
            }
        })?;
    provider.update_datetime = Some(DateTime::now(&TzArg::Name(zone)).map_err(internal)?);
    Ok(empty())
}

fn update(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let mut signature = Signature::new(row.1);
    if row.2 == "fastapi_prediction_update_provider" {
        signature = signature.param(provider_param()?);
    }
    for key in ["force_update", "force_enable"] {
        signature = signature.param(parameter(
            key,
            Type::optional(Type::Bool),
            DefaultArg::Value(Value::Bool(false)),
        )?);
    }
    let args = signature.solve(request)?;
    const TITLE: &str = "Prediction update failed";
    let (force_enable, force_update) = (flag(&args, "force_enable"), flag(&args, "force_update"));
    if let Some(id) = text(&args, "provider_id") {
        check_provider(state, id, TITLE)?;
        state.runtime.update_provider(
            state.config,
            state.measurement,
            state.prediction,
            id,
            force_enable,
            force_update,
        )
    } else {
        state.runtime.update(
            state.config,
            state.measurement,
            state.prediction,
            force_enable,
            force_update,
        )
    }
    .map_err(|e| {
        if is_update_error(&e) {
            problem(503, TITLE, &e.message)
        } else {
            internal(e)
        }
    })?;
    Ok(empty())
}

// A compact array can expand into millions of Value objects, union errors
// and records long before it hits the HTTP byte limit. Check before decoding
// nested values, including those in UTF-16/32 requests.
fn oversized(body: &[u8]) -> bool {
    let decoded;
    let body = if body.iter().take(4).any(|b| matches!(b, 0 | 0xfe | 0xff)) {
        decoded = eos_http::body::decode_json_bytes(body).ok();
        decoded.as_ref().map_or(body, String::as_bytes)
    } else {
        body
    };
    let mut depth = 0usize;
    let mut entries = 0;
    let mut quoted = false;
    let mut escaped = false;
    for &byte in body {
        if quoted {
            if escaped {
                escaped = false;
            } else if byte == b'\\' {
                escaped = true;
            } else if byte == b'"' {
                quoted = false;
            }
            continue;
        }
        match byte {
            b'"' => quoted = true,
            b'[' | b'{' => {
                depth += 1;
                entries += 1;
            }
            b']' | b'}' => depth = depth.saturating_sub(1),
            b',' => entries += 1,
            _ => continue,
        }
        if depth > 64 || entries > 250_000 {
            return true;
        }
    }
    false
}

/// Dispatch a matched `fastapi_prediction_*` or legacy forecast operation.
///
/// # Errors
/// Returns the validation, problem or unexpected exception for the HTTP layer.
pub fn handle(row: &RouteRow, request: Request, state: &mut State<'_>) -> HandlerResult {
    if row.4 && oversized(&request.body) {
        return Err(problem(
            413,
            "Prediction input too large",
            "Too many entries or nesting levels in the request body.",
        ));
    }
    state.prediction.configure(state.config).map_err(internal)?;
    match row.2 {
        "fastapi_prediction_providers_get" => {
            let args = Signature::new(row.1)
                .param(optional("enabled", Type::Bool)?)
                .solve(&request)?;
            let enabled = state.prediction.enabled_provider_ids(state.config);
            let mut ids = state.prediction.provider_ids();
            if let Some(Value::Bool(want)) = args.get("enabled") {
                ids.retain(|id| enabled.contains(id) == *want);
            }
            ids.sort_unstable();
            strings(row, ids.into_iter().map(str::to_owned))
        }
        "fastapi_prediction_keys_get" => {
            let mut keys = state.prediction.record_keys(state.config);
            keys.sort_unstable();
            strings(row, keys)
        }
        "fastapi_prediction_series_get" => query::read(row, &request, state, query::Read::Series),
        "fastapi_prediction_list_get" => query::read(row, &request, state, query::Read::List),
        "fastapi_prediction_overview_get" => overview::stores::read(row, &request, state),
        "fastapi_prediction_dataframe_get" => query::read(row, &request, state, query::Read::Frame),
        "fastapi_prediction_range_delete" => query::delete(row, &request, state),
        "fastapi_prediction_import_provider" => import(row, &request, state),
        "fastapi_prediction_update" | "fastapi_prediction_update_provider" => {
            update(row, &request, state)
        }
        "fastapi_prediction_pvforecast_modules_get" => {
            strings(row, (state.modules)().map_err(internal)?.iter().cloned())
        }
        "fastapi_prediction_pvforecast_inverters_get" => {
            strings(row, (state.inverters)().map_err(internal)?.iter().cloned())
        }
        "fastapi_gesamtlast"
        | "fastapi_gesamtlast_simple"
        | "fastapi_strompreis"
        | "fastapi_pvforecast" => legacy::forecast(row, &request, state),
        _ => Err(internal(())),
    }
}
