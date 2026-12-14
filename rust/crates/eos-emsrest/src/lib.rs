//! Energy management, optimization and resource status handlers of `server/eos.py`.
//! The server serializes these and scheduled runs on one worker.

mod services;

use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_emplan::emplan::plan::resource_status;
use eos_ems::{EnergyManagement, Error, Mode, RunInputs, RunOptions, Services};
use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::RouteRow,
    params::{Arguments, Default as ParamDefault, Location, Param, Signature},
    problem::{EosProblem, HttpException, Raised},
    request::Request,
    response::Response,
};
use eos_legacy::{Compatibility, Legacy, configured_request, hourly_request};
use eos_optimization::{
    devices::{ResourceKey, ResourceRegistry},
    requestmodel::energy_management_run_request,
};
use eos_pydantic::{
    schema::{Meta, Type},
    serialize::{DumpOptions, model_dump_json},
    value::{Dict, Value},
};
use eos_time::{datetime::DateTime, tz::TzArg};
use services::Publishing;
pub use services::with_legacy;

/// References to the worker's persistent state for a single request.
pub struct State<'a> {
    /// Live settings, also writable by adapters.
    pub config: &'a mut ConfigEos,
    /// Measurements shared with acquisition and the prediction providers.
    pub measurement: &'a mut Measurement,
    /// Latest successful plan and optimization results.
    pub ems: &'a mut EnergyManagement,
    /// Worker services without the [with_legacy] wrapper.
    pub services: &'a mut dyn Services,
    /// Historical results and reports shared with scheduled optimization.
    pub legacy: &'a mut Legacy,
    /// Latest device reports indexed by resource and actuator.
    pub resources: &'a mut ResourceRegistry,
}

const REPRESENTATION: &str = "Plan cannot be represented in the historical solution format";
const SOLUTION: &str = "Optimization solution retrieval failed";

/// Answer a matched row of `eos_http::eosroutes::ROUTES`.
///
/// # Errors
/// Returns the exception for the HTTP application's problem handlers.
pub fn handle(row: &RouteRow, request: Request, state: &mut State<'_>) -> HandlerResult {
    match row.2 {
        "fastapi_devices_status_get" | "fastapi_devices_status_put" => {
            resource(row, &request, state.resources)
        }
        "fastapi_energy_management_run_post" | "fastapi_optimize_config" => {
            run(row, &request, state)
        }
        "fastapi_optimize" => hourly(row, &request, state),
        "fastapi_energy_management_plan_get" => json(state.ems.plan().ok_or_else(|| {
            EosProblem::new(
                404, "Optimization plan retrieval failed",
                "Can not get the optimization plan.\nDid you configure automatic optimization?\nDid you run the optimization/ energy management?",
            )
        })?),
        "fastapi_energy_management_thermal_plan_get" => {
            let outcome = state.ems.planning_outcome().ok_or_else(|| {
                EosProblem::new(
                    404, "Thermal plan retrieval failed",
                    "Can not get the thermal plan.\nDid you run the energy management with the 'OHMRAKEL42' algorithm?",
                )
            })?;
            json(&Value::List(outcome.thermal_plans.clone()))
        }
        "fastapi_energy_management_optimization_solution_get" => {
            let solution = state.ems.optimization_solution().ok_or_else(|| {
                EosProblem::new(
                    404, SOLUTION,
                    "Can not get the optimization solution.\nDid you configure automatic optimization?\nDid you run the optimization/ energy management?",
                )
            })?;
            json(&solution.as_json().map_err(unexpected)?)
        }
        "fastapi_energy_management_optimization_solution_algorithm_get" => {
            json(state.ems.ohmrakel42_solution().ok_or_else(|| {
                EosProblem::new(404, SOLUTION, "Run the energy management optimization first.")
            })?)
        }
        "fastapi_energy_management_optimization_solution_genetic_get" => {
            historical(state.legacy.genetic(), "Run configured optimization first.")
        }
        "fastapi_energy_management_optimization_solution_genetic0_get" => {
            historical(state.legacy.genetic0(), "Submit an hourly or configured run first.")
        }
        "fastapi_energy_management_optimization_solution_unknown_get" => {
            let args = Signature::new(row.1)
                .param(parameter(Location::Path, "algorithm", Type::Str, ParamDefault::Required)?)
                .solve(&request)?;
            Err(EosProblem::new(422, "Unknown optimization algorithm", &argument(&args, "algorithm")?.str()).into())
        }
        "fastapi_energy_management_optimization_solution_genetic_pdf_get" => pdf(
            state.legacy.configured_pdf(),
            "optimization-genetic.pdf",
            "Run the configuration-based energy management optimization first.",
        ),
        "get_pdf" => pdf(
            state.legacy.hourly_pdf(),
            "optimization-report.pdf",
            "Submit an hourly optimization request to POST /optimize first.",
        ),
        _ => Err(Raised::other("RuntimeError", "Unexpected energy management route")),
    }
}

// Plans are already validated during publication. Dump by alias
// directly to preserve Pydantic's float and null formats without cloning a plan.
fn json(value: &Value) -> HandlerResult {
    let text = model_dump_json(
        value,
        &DumpOptions {
            by_alias: true,
            ..Default::default()
        },
        None,
    )
    .map_err(|error| Raised::other(error.class, &error.message))?;
    Ok(Reply::Response(Response::json_bytes(
        200,
        text.into_bytes(),
        &[],
    )))
}

fn pdf(bytes: eos_ems::Result<Option<&[u8]>>, filename: &str, missing: &str) -> HandlerResult {
    // As in the Python GET handlers, a rendering exception is a server error,
    // even when its class would be a validation error during planning.
    let bytes = bytes.map_err(unexpected)?.ok_or_else(|| {
        EosProblem::new(
            404,
            "Optimization solution report retrieval failed",
            missing,
        )
    })?;
    Ok(Reply::Response(Response::new(
        200,
        bytes.to_vec(),
        Some("application/pdf"),
        &[(
            "Content-Disposition",
            &format!("inline; filename=\"{filename}\""),
        )],
    )))
}

fn historical(result: eos_ems::Result<Option<&Value>>, missing: &str) -> HandlerResult {
    let value = result.map_err(|error| {
        EosProblem::new(
            409,
            REPRESENTATION,
            &format!("{error} Use /v1/energy-management/optimization/solution/OHMRAKEL42."),
        )
    })?;
    json(value.ok_or_else(|| EosProblem::new(404, "No optimization result", missing))?)
}

fn parameter(
    location: Location,
    name: &str,
    ty: Type,
    default: ParamDefault,
) -> Result<Param, Raised> {
    Param::new(location, name, &ty, default)
        .map_err(|error| Raised::other(&error.class, &error.message))
}

fn argument<'a>(args: &'a Arguments, name: &str) -> Result<&'a Value, Raised> {
    args.get(name)
        .ok_or_else(|| Raised::other("RuntimeError", "Missing validated argument"))
}

fn unexpected(error: Error) -> Raised {
    Raised::other(error.class, &error.message)
}

fn planning_error(error: Error, status: u16, title: &str) -> Raised {
    if error.is_value_error() || error.class == "ValidationError" {
        EosProblem::new(status, title, &error.message).into()
    } else {
        unexpected(error)
    }
}

fn configured_error(error: Error) -> Raised {
    if error.class == "LegacyRepresentationError" {
        EosProblem::new(
            409,
            REPRESENTATION,
            &format!("{error} Use /v1/energy-management/run."),
        )
        .into()
    } else {
        planning_error(error, 503, "Optimization failed")
    }
}

fn run(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let compatibility_run = row.2 == "fastapi_optimize_config";
    let class = if compatibility_run {
        configured_request()
    } else {
        energy_management_run_request()
    };
    let mut body = parameter(
        Location::Query,
        "parameters",
        Type::Model(class.clone()),
        ParamDefault::Value(Value::Dict(Dict::new())),
    )?;
    body.validate_default = true;
    let args = Signature::new(row.1).body(body).solve(request)?;
    if !request.query_pairs().is_empty() {
        return Err(EosProblem::new(
            422,
            "Invalid optimization query",
            "Configure optimization settings; query overrides are not supported.",
        )
        .into());
    }
    let body = argument(&args, "parameters")?;
    let native_error = |error| planning_error(error, 422, "Planning failed");
    let (request, compatibility) = if compatibility_run {
        let (inputs, compatibility) = Compatibility::from_model(body).map_err(configured_error)?;
        (inputs, Some(compatibility))
    } else {
        (RunInputs::from_model(body).map_err(native_error)?, None)
    };
    let options = RunOptions {
        mode: Some(Mode::Optimization),
        request,
        binary_discharge: compatibility_run,
        ..Default::default()
    };
    let result = state.ems.run_mut(
        state.config,
        state.measurement,
        &mut Publishing {
            services: state.services,
            legacy: state.legacy,
            compatibility,
        },
        &options,
    );
    if compatibility_run {
        let missing = || {
            EosProblem::new(
                503,
                "Optimization failed",
                "No new solution was produced. Check configured devices and forecast coverage.",
            )
        };
        result.map_err(configured_error)?.ok_or_else(missing)?;
        json(
            state
                .legacy
                .genetic()
                .map_err(configured_error)?
                .ok_or_else(missing)?,
        )
    } else {
        let published = result.map_err(native_error)?.ok_or_else(|| {
            EosProblem::new(
                503,
                "Planning produced no plan",
                "The energy management is disabled or did not complete.",
            )
        })?;
        json(&published.energy_management_plan)
    }
}

fn hourly(row: &RouteRow, request: &Request, state: &mut State<'_>) -> HandlerResult {
    let query = Location::Query;
    let args = Signature::new(row.1)
        .param(parameter(
            query,
            "start_hour",
            Type::annotated(
                Type::optional(Type::Int),
                vec![Meta::Ge(0.into()), Meta::Le(23.into())],
            ),
            ParamDefault::Value(Value::None),
        )?)
        .param(parameter(
            query,
            "ngen",
            Type::optional(Type::Int),
            ParamDefault::Value(Value::None),
        )?)
        .body(parameter(
            query,
            "parameters",
            Type::Model(hourly_request().clone()),
            ParamDefault::Required,
        )?)
        .solve(request)?;
    let hour = match argument(&args, "start_hour")? {
        Value::Int(hour) => hour.as_i64(),
        _ => None,
    };
    let zone = state
        .config
        .get_nested_value("general/timezone")
        .map_err(|_| Raised::other("RuntimeError", "Cannot read configured time zone"))?;
    let zone = zone
        .as_str_like()
        .map_or(TzArg::Local, |s| TzArg::Name(s.into()));
    let now = DateTime::now(&zone).map_err(|error| unexpected(error.into()))?;
    let value = state
        .legacy
        .optimize_hourly(argument(&args, "parameters")?, &now, hour)
        .map_err(|error| planning_error(error, 422, "Hourly planning failed"))?;
    json(&value)
}

fn resource(row: &RouteRow, request: &Request, resources: &mut ResourceRegistry) -> HandlerResult {
    let query = Location::Query;
    let mut signature = Signature::new(row.1)
        .param(parameter(
            query,
            "resource_id",
            Type::Str,
            ParamDefault::Required,
        )?)
        .param(parameter(
            query,
            "actuator_id",
            Type::optional(Type::Str),
            ParamDefault::Value(Value::None),
        )?);
    if row.0 == "PUT" {
        signature = signature.body(parameter(
            query,
            "status",
            resource_status(),
            ParamDefault::Required,
        )?);
    }
    let args = signature.solve(request)?;
    let resource = argument(&args, "resource_id")?;
    let actuator = argument(&args, "actuator_id")?;
    let key = ResourceKey {
        resource_id: resource.str(),
        actuator_id: actuator.as_str_like().map(str::to_owned),
    };
    let display = || {
        format!(
            "resource_id={} actuator_id={}",
            resource.repr(),
            actuator.repr()
        )
    };
    if let Some(status) = args.get("status") {
        let now = DateTime::now(&TzArg::Local).map_err(|error| unexpected(error.into()))?;
        resources
            .update_status(key.clone(), status, &now)
            .map_err(|error| {
                HttpException::new(
                    400,
                    &format!(
                        "Error on resource status update key='{}', status='{}': {error}",
                        display(),
                        status.str()
                    ),
                )
            })?;
    } else if !resources.status_exists(&key) {
        return Err(
            HttpException::new(404, &format!("Key '{}' is not available.", display())).into(),
        );
    }
    json(resources.status_latest(&key).ok_or_else(|| {
        HttpException::new(404, &format!("Key '{}' does not have a status.", display()))
    })?)
}

#[cfg(test)]
mod tests {
    use super::*;
    use eos_http::log::MemoryLog;

    #[test]
    fn pdf_render_failure_is_an_internal_error_even_for_value_errors() {
        let failure = Error::value("invalid report timestamp");
        let Err(error) = pdf(Err(failure), "optimization-genetic.pdf", "missing") else {
            panic!("expected a rendering failure");
        };
        let log = MemoryLog::default();
        let response = eos_http::problem::handle(&error, &Request::default(), &log);
        assert_eq!(response.status, 500);
        let problem: serde_json::Value = serde_json::from_slice(&response.body).unwrap();
        assert_eq!(problem["detail"], "An unexpected error occurred.");
        assert!(
            log.take()
                .iter()
                .any(|entry| entry.message == "invalid report timestamp")
        );
    }
}
