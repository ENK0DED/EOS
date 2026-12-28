//! Measurement operations of server/eos.py and server/rest/measurement.py.
//!
//! The server owns these services on one worker. Call [eos_config::measurement::refresh] after changing
//! settings, before handing the next request or planning run to the worker.

mod legacy;
mod measurement;
mod series;

use std::sync::Arc;

use eos_config::config::ConfigEos;
use eos_data::DataError;
use eos_data::measurement::Measurement;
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

/// `_location_timezone()`: the time zone of the location, UTC if it has none.
fn location_timezone(config: &ConfigEos) -> std::result::Result<String, Raised> {
    let zone = config.get_nested_value("general/timezone").map_err(|e| {
        let e = DataError::from_model(e);
        Raised::other(&e.class, &e.py_str())
    })?;
    Ok(zone.as_str_like().unwrap_or("UTC").to_owned())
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
