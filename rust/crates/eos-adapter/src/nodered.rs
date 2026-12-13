//! `adapter/nodered.py:NodeREDAdapter._update_data`.

use eos_config::config::ConfigEos;
use eos_emplan::emplan::plan::get_active_instructions;
use eos_loadfeed::support::{check_body, field, http_error};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};

use crate::{Error, Result, adapterabc::mode};

fn controls(plan: &Value) -> Result<Dict> {
    let mut data = Dict::new();
    for instruction in get_active_instructions(plan, None).map_err(Error::from_core)? {
        let id = field(&instruction, "id").as_str_like().ok_or_else(|| {
            Error::new(
                "AttributeError",
                "'NoneType' object has no attribute 'find'",
            )
        })?;
        // Node-RED splits on the first @. BaseInstruction.resource_id uses the last.
        let resource = id.split_once('@').map_or(id, |(prefix, _)| prefix);
        let mode = mode(&instruction);
        let name = mode.as_ref().map_or("<unknown>", |m| m.id);
        let factor = mode
            .as_ref()
            .map_or(Value::Float(0.0), |m| m.factor.clone());
        data.insert(format!("{resource}_op_mode").into(), name.into());
        data.insert(format!("{resource}_op_factor").into(), factor);
        if let Some(threshold) = mode.and_then(|m| m.threshold) {
            data.insert(
                format!("{resource}_peak_shaving_threshold_w").into(),
                threshold.clone(),
            );
        }
    }
    Ok(data)
}

pub(crate) fn update(
    config: &ConfigEos,
    transport: &dyn Transport,
    plan: Option<&Value>,
) -> Result<()> {
    let settings = config
        .get_nested_value("adapter/nodered")
        .map_err(Error::from_model)?;
    let server = format!(
        "http://{}:{}",
        field(&settings, "host").str(),
        field(&settings, "port").str()
    );
    let (method, stage, data) = match plan {
        Some(plan) => ("POST", "control_dispatch", controls(plan)?),
        None => ("GET", "data_aquisition", Dict::new()),
    };
    let args = Arguments {
        json: Some(Value::Dict(data)),
        timeout: Timeout::both(Seconds::Int(5)),
        ..Arguments::default()
    };
    let failure =
        |detail: String| Error::runtime(format!("NodeRED `{stage}` fails at `{server}`: {detail}"));
    let response =
        eos_requests::request(transport, method, &format!("{server}/eos/{stage}"), &args)
            .map_err(|error| failure(error.to_string()))?;
    if response.raise_for_status().is_err() {
        check_body(&response.content)?;
        let detail = match response.json() {
            Ok(Value::Dict(body)) => body.get_str("detail").map(Value::str),
            Ok(other) => {
                return Err(Error::new(
                    "AttributeError",
                    format!("'{}' object has no attribute 'get'", other.type_name()),
                ));
            }
            Err(_) => None,
        };
        let detail = match detail {
            Some(detail) => detail,
            None => format!(
                "No error details for data '{}' '{}'",
                args.json.as_ref().map(Value::repr).unwrap_or_default(),
                response.text().map_err(http_error)?
            ),
        };
        return Err(failure(detail));
    }
    if plan.is_none() {
        // A successful HTTP exchange alone doesn't advance update_datetime.
        check_body(&response.content)?;
        response.json().map_err(http_error)?;
    }
    Ok(())
}
