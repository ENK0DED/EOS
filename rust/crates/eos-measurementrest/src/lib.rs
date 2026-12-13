//! Measurement operations of server/eos.py and server/rest/measurement.py.
//!
//! The server owns these services on one worker. Call [refresh] after changing
//! settings, before handing the next request or planning run to the worker.

mod legacy;
mod measurement;
mod series;

use std::sync::Arc;

use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_data::sequence::SequenceSettings;
use eos_data::{DataError, Result};
use eos_ems::EnergyManagement;
use eos_http::app::{HandlerResult, Reply, ResponseModel};
use eos_http::encode::render_reply;
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Default, Location, Param};
use eos_http::problem::Raised;
use eos_http::request::Request;
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{PyErrorValue, Value};

/// Mutable worker services borrowed for a single request.
pub struct State<'a> {
    /// Live settings, including battery profiles and optional estimates.
    pub config: &'a mut ConfigEos,
    /// The same sequence used by planning and retention.
    pub measurement: &'a mut Measurement,
    /// Supplies the default start for undated imports.
    pub ems: &'a mut EnergyManagement,
}

/// MeasurementDataRecord.configured_data_keys adds computed device keys to
/// the channels and legacy meters that Measurement reads from its settings.
///
/// # Errors
/// Missing measurement settings or invalid device measurement keys.
pub fn settings(config: &ConfigEos) -> Result<(&Value, Vec<String>)> {
    let section = config
        .section("measurement")
        .ok_or_else(|| DataError::runtime("Missing measurement settings"))?;
    let Value::List(keys) = config
        .get_nested_value("devices/measurement_keys")
        .map_err(DataError::from_model)?
    else {
        return Err(DataError::type_error("Expected device measurement keys"));
    };
    let keys = keys
        .into_iter()
        .map(|key| match key {
            Value::Str(name) => Ok(name),
            _ => Err(DataError::type_error("Expected a device measurement key")),
        })
        .collect::<Result<_>>()?;
    Ok((section, keys))
}

/// Construct the measurement sequence. Attach its store and load history separately.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn create(config: &ConfigEos, common: SequenceSettings) -> Result<Measurement> {
    let (section, keys) = settings(config)?;
    Measurement::with_settings(section, &keys, common)
}

/// Apply updated settings without discarding history, dirty records or the store.
///
/// # Errors
/// Invalid measurement or device settings.
pub fn refresh(
    config: &ConfigEos,
    measurement: &mut Measurement,
    common: SequenceSettings,
) -> Result<()> {
    let (section, keys) = settings(config)?;
    measurement.reconfigure(section, &keys, common)
}

fn schema_error(e: PyErrorValue) -> Raised {
    Raised::other(&e.class, &e.message)
}

fn required(name: &str, ty: Type) -> std::result::Result<Param, Raised> {
    Param::new(Location::Query, name, &ty, Default::Required).map_err(schema_error)
}

fn defaulted(name: &str, ty: Type, value: impl Into<Value>) -> std::result::Result<Param, Raised> {
    Param::new(Location::Query, name, &ty, Default::Value(value.into())).map_err(schema_error)
}

fn argument<'a>(args: &'a Arguments, name: &str) -> std::result::Result<&'a Value, Raised> {
    args.get(name)
        .ok_or_else(|| Raised::other("RuntimeError", "Missing validated argument"))
}

fn text<'a>(args: &'a Arguments, name: &str) -> std::result::Result<&'a str, Raised> {
    argument(args, name)?
        .as_str_like()
        .ok_or_else(|| Raised::other("TypeError", "Expected text"))
}

/// FastAPI's annotated replies use Pydantic's float, nonfinite and date encoding.
fn respond(row: &RouteRow, content: Value, ty: Type) -> HandlerResult {
    let adapter = TypeAdapter::try_new(&ty).map_err(schema_error)?;
    let model = ResponseModel::Model(Arc::new(adapter), Arc::new(ty));
    render_reply(
        Reply::Content(content),
        &model,
        &format!("{} {}", row.0, row.1),
    )
    .map(Reply::Response)
}

/// Execute the selected measurement route under the worker's eos-time context.
///
/// # Errors
/// Request validation errors, EOS problem details or an unexpected service error.
pub fn handle(row: &RouteRow, request: Request, state: &mut State<'_>) -> HandlerResult {
    if row.2.starts_with("fastapi_measurement_") {
        legacy::handle(row, &request, state)
    } else {
        measurement::handle(row, &request, state)
    }
}
