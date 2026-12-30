//! `adapter/nodered.py:NodeREDAdapter._update_data`.

use eos_config::config::ConfigEos;
use eos_emplan::emplan::plan::get_active_instructions;
use eos_loadfeed::support::{check_body, field};
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Arguments, Seconds, Timeout, Transport};

use crate::dispatch::{instruction_payload, resource_id};
use crate::{Error, Result};

fn controls(plan: &Value) -> Result<Dict> {
    if matches!(plan, Value::None) {
        // The reference does not check for a missing plan here: only this adapter fails.
        return Err(Error::new(
            "AttributeError",
            "'NoneType' object has no attribute 'get_active_instructions'",
        ));
    }
    let mut data = Dict::new();
    for instruction in get_active_instructions(plan, None).map_err(Error::from_core)? {
        let resource = resource_id(&instruction)?;
        // Node-RED keeps the mode id as it is and lists other instruction types as unknown.
        let (mode, values) =
            instruction_payload(&instruction).unwrap_or_else(|| ("<unknown>", Dict::new()));
        let factor = values
            .get_str("operation_mode_factor")
            .cloned()
            .unwrap_or(Value::Float(0.0));
        data.insert(format!("{resource}_op_mode").into(), mode.into());
        data.insert(format!("{resource}_op_factor").into(), factor);
        for key in ["peak_shaving_threshold_w", "pv_charge_limit_w"] {
            if let Some(value) = values.get_str(key) {
                data.insert(format!("{resource}_{key}").into(), value.clone());
            }
        }
    }
    Ok(data)
}

const MODULE: &str = "adapter.nodered";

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
    let data = Value::Dict(data);
    eos_log::info!(MODULE, "NodeRED {stage} at {server}: {}", data.repr());
    let args = Arguments {
        json: Some(data),
        timeout: Timeout::both(Seconds::Int(5)),
        ..Arguments::default()
    };
    let failure = |detail: String| {
        let message = format!("NodeRED `{stage}` fails at `{server}`: {detail}");
        eos_log::error!(MODULE, "{message}");
        Error::runtime(message)
    };
    let response =
        eos_requests::request(transport, method, &format!("{server}/eos/{stage}"), &args)
            .map_err(|error| failure(error.message().to_owned()))?;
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
                response.shown()
            ),
        };
        return Err(failure(detail));
    }
    // The acquisition only notifies Node-RED: any answer is accepted, also one that is no
    // JSON.
    Ok(())
}
