//! `GET /v1/energy-management/reports` and `/reports/{report_id}`.

use std::{io, path::Path};

use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::RouteRow,
    params::{Default as ParamDefault, Location, Param, Signature},
    problem::{EosProblem, Raised},
    request::Request,
    response::Response,
};
use eos_pydantic::{
    ext::UuidType,
    schema::Type,
    serialize::{DumpOptions, model_dump_json},
    uuid::Uuid,
    value::Value,
};

use crate::{list_reports, load_report};

fn unexpected(error: io::Error) -> Raised {
    Raised::other("OSError", &error.to_string())
}

/// Answer one of the two routes from the reports below `output`.
///
/// # Errors
/// The exception for the HTTP application's problem handlers.
pub fn handle(
    row: &RouteRow,
    request: &Request,
    output: Option<&Path>,
    warn: &mut dyn FnMut(&'static str),
) -> HandlerResult {
    if row.2 == "fastapi_energy_management_reports_get" {
        let reports = list_reports(output, warn).map_err(unexpected)?;
        let list = Value::List(reports.iter().map(crate::Summary::value).collect());
        let text = model_dump_json(&list, &DumpOptions::default(), None)
            .map_err(|error| Raised::other(error.class, &error.message))?;
        return Ok(Reply::Response(Response::json_bytes(
            200,
            text.into_bytes(),
            &[("cache-control", "no-store")],
        )));
    }
    let parameter = |location, name, ty, default| {
        Param::new(location, name, &ty, default)
            .map_err(|error| Raised::other(&error.class, &error.message))
    };
    let args = Signature::new(row.1)
        .param(parameter(
            Location::Path,
            "report_id",
            UuidType::annotation(),
            ParamDefault::Required,
        )?)
        .param(parameter(
            Location::Query,
            "download",
            Type::Bool,
            ParamDefault::Value(Value::Bool(false)),
        )?)
        .solve(request)?;
    let id = args
        .get("report_id")
        .and_then(|id| Uuid::parse_str(&id.str()).ok())
        .ok_or_else(|| Raised::other("RuntimeError", "Missing validated argument"))?;
    let content = load_report(output, &id).map_err(|error| match error.kind() {
        io::ErrorKind::NotFound => {
            EosProblem::new(404, "Report unavailable", &id.hyphenated()).into()
        }
        _ => unexpected(error),
    })?;
    let mut headers = vec![("Cache-Control", "no-store")];
    let disposition = format!("attachment; filename=\"{}.json\"", id.hyphenated());
    if matches!(args.get("download"), Some(Value::Bool(true))) {
        headers.push(("Content-Disposition", &disposition));
    }
    Ok(Reply::Response(Response::json_bytes(
        200, content, &headers,
    )))
}
