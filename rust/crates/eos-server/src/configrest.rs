//! Configuration endpoints of `server/eos.py`. Validation precedes mutation,
//! and masked settings are omitted from writes so their sources are preserved.

use eos_commonsettings::optimization::client_optimization_settings;
use eos_config::base::attr;
use eos_config::config::ConfigEos;
use eos_config::error::{Error, class_of, raised, value_error};
use eos_http::app::{HandlerResult, Reply};
use eos_http::body::json_loads;
use eos_http::encode::json_response;
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Default as ParamDefault, Location, Param, Signature};
use eos_http::problem::{EosProblem, Exception, Raised};
use eos_http::request::Request;
use eos_pydantic::errors::LocItem;
use eos_pydantic::model::{model_validate, setattr};
use eos_pydantic::schema::Type;
use eos_pydantic::serialize::{DumpOptions, model_dump};
use eos_pydantic::value::{Dict, Value, py_eq};

use crate::secrets::{is_masked, is_secret_key, mask_value, redact, strip_masked};

fn unexpected(error: Error) -> Raised {
    Raised::other(class_of(&error), &error.to_string())
}

fn config_error(error: crate::Error) -> Error {
    raised(error.class, error.message)
}

/// `_config_update_error` deliberately excludes rejected input and context.
fn update_error(error: Error, path: &str) -> Raised {
    let detail = match error {
        Error::Validation(validation) => validation
            .errors
            .iter()
            .map(|line| {
                let at = line
                    .loc
                    .iter()
                    .map(|item| match item {
                        LocItem::Str(s) => s.clone(),
                        LocItem::Int(i) => i.to_string(),
                    })
                    .collect::<Vec<_>>()
                    .join(".");
                format!("{at}: {}", line.kind.message(validation.input_type))
            })
            .collect::<Vec<_>>()
            .join("\n"),
        Error::Raised(e) => e.message,
    };
    let detail = if path.is_empty() {
        detail
    } else {
        format!("{path}: {detail}")
    };
    EosProblem::new(400, "Error on update of configuration", &detail).into()
}

fn response(value: &Value) -> HandlerResult {
    Ok(Reply::Response(json_response(200, value)?))
}

fn read_key(config: &ConfigEos, path: &str) -> HandlerResult {
    let read = || -> Result<Value, Error> {
        let value = config.value_json_data(&config.get_nested_value(path)?)?;
        let key = path
            .trim_matches('/')
            .rsplit('/')
            .next()
            .unwrap_or_default();
        if is_secret_key(key) && !matches!(value, Value::Dict(_) | Value::List(_)) {
            return Ok(mask_value(key, &value));
        }
        redact(&value).map_err(config_error)
    };
    let result = read().map_err(|error| {
        let mut problem = EosProblem::new(
            if class_of(&error) == "KeyError" {
                404
            } else {
                400
            },
            "Error on config value retrieval",
            &format!("{error},'{path}', "),
        );
        problem.cause = Some(Exception::new(class_of(&error), &error.to_string()));
        problem
    })?;
    response(&result)
}

fn write_key(
    config: &mut ConfigEos,
    path: &str,
    value: &Value,
    logger: Option<&eos_logging::Logger>,
) -> Result<(), Error> {
    let keys = path.trim_matches('/').split('/');
    let last = keys.clone().next_back().unwrap_or_default();
    if is_secret_key(last) && is_masked(last, value) {
        config.get_nested_value(path)?;
        return Ok(());
    }
    if matches!(value, Value::Dict(_)) {
        let mut update = strip_masked(value).map_err(config_error)?;
        if !py_eq(value, &update) {
            if keys.clone().count() > 256 {
                return Err(value_error("Configuration path is too deep."));
            }
            for key in keys.clone().rev() {
                update = Value::Dict(Dict::from_str_pairs(vec![(key.to_owned(), update)]));
            }
            if let Value::Dict(update) = update {
                return config.merge_settings_from_dict(&update);
            }
        }
    }
    if let Some(logger) = logger
        && keys.clone().next() == Some("logging")
    {
        return config.set_nested_value_tracked(path, value, &|config| {
            logger
                .update(config)
                .map_err(|e| value_error(e.to_string()))
        });
    }
    config.set_nested_value_detailed(path, value)
}

fn write_settings(
    config: &mut ConfigEos,
    settings: &Value,
    request: &Request,
) -> Result<(), Error> {
    // The dependency _request_json sees former keys ignored by SettingsEOS.
    let raw = json_loads(&request.body).map_err(|_| value_error("Invalid settings"))?;
    let update = config.scoped(|| -> Result<Value, Error> {
        let mut settings = settings.clone();
        if let Some(devices) = config.converted_devices(&raw)? {
            let devices = model_validate(&config.classes().devices, &Value::Dict(devices), None)?;
            setattr(&mut settings, "devices", devices)?;
        }
        if let Some(input @ Value::Dict(_)) = attr(&raw, "optimization")
            && matches!(attr(&settings, "optimization"), Some(Value::Model(_)))
        {
            let class = config
                .classes()
                .section("optimization")
                .ok_or_else(|| value_error("Missing optimization model"))?;
            let optimization = model_validate(class, &client_optimization_settings(input)?, None)?;
            setattr(&mut settings, "optimization", optimization)?;
        }
        let options = DumpOptions {
            exclude_none: true,
            exclude_unset: true,
            exclude_computed_fields: true,
            ..DumpOptions::default()
        };
        let update = model_dump(&settings, &options).map_err(|e| raised(e.class, e.message))?;
        strip_masked(&update).map_err(config_error)
    })?;
    let Value::Dict(update) = update else {
        return Err(value_error("Invalid settings"));
    };
    config.merge_settings_from_dict(&update)
}

fn arguments(row: &RouteRow, request: &Request, config: &ConfigEos) -> Result<Arguments, Raised> {
    let param = |location, name: &str, ty: &Type, default| {
        Param::new(location, name, ty, default).map_err(|e| Raised::other(&e.class, &e.message))
    };
    let mut signature = Signature::new(row.1);
    match row.2 {
        "fastapi_config_revert_put" => {
            signature = signature.param(param(
                Location::Query,
                "backup_id",
                &Type::Str,
                ParamDefault::Required,
            )?);
        }
        "fastapi_config_put" => {
            let model = Type::Model(config.classes().settings_eos.model.clone());
            signature = signature.body(param(
                Location::Query,
                "settings",
                &model,
                ParamDefault::Required,
            )?);
        }
        "fastapi_config_get_key" | "fastapi_config_put_key" => {
            signature = signature.param(param(
                Location::Path,
                "path",
                &Type::Str,
                ParamDefault::Required,
            )?);
            if row.0 == "PUT" {
                signature = signature.body(param(
                    Location::Query,
                    "value",
                    &Type::Any,
                    ParamDefault::Value(Value::None),
                )?);
            }
        }
        _ => (),
    }
    config.scoped(|| signature.solve(request))
}

/// Dispatch the eight configuration operations on the worker's active configuration.
///
/// # Errors
///
/// Returns request validation errors, EOS problem details or an internal error
/// for an unexpected filesystem or configuration failure.
pub fn handle(row: &RouteRow, request: Request, config: &mut ConfigEos) -> HandlerResult {
    handle_with_logger(row, request, config, None, &mut false)
}

enum Change {
    Read,
    Edited,
    Saved,
}

pub(crate) fn handle_with_logger(
    row: &RouteRow,
    request: Request,
    config: &mut ConfigEos,
    logger: Option<&eos_logging::Logger>,
    pending: &mut bool,
) -> HandlerResult {
    let args = arguments(row, &request, config)?;
    let argument = |name| {
        args.get(name)
            .ok_or_else(|| Raised::other("KeyError", name))
    };
    let text = |name| {
        argument(name)?
            .as_str_like()
            .ok_or_else(|| Raised::other("TypeError", name))
    };
    let generation = config.settings_generation();
    let change = match row.2 {
        "fastapi_config_backup_get" => {
            return Ok(Reply::Content(Value::Dict(
                config.verified_backups().map_err(unexpected)?,
            )));
        }
        "fastapi_config_reset_post" => {
            config.reset_settings().map_err(unexpected)?;
            Change::Saved
        }
        "fastapi_config_revert_put" => {
            config
                .revert_settings(text("backup_id")?)
                .map_err(unexpected)?;
            Change::Edited
        }
        "fastapi_config_file_put" => {
            if let Some(reason) = config.planning_block() {
                return Err(EosProblem::new(409, "Configuration not saved", reason).into());
            }
            config.to_config_file().map_err(unexpected)?;
            Change::Saved
        }
        "fastapi_config_get" => Change::Read,
        "fastapi_config_put" => {
            write_settings(config, argument("settings")?, &request)
                .map_err(|e| update_error(e, ""))?;
            Change::Edited
        }
        "fastapi_config_get_key" => return read_key(config, text("path")?),
        "fastapi_config_put_key" => {
            let path = text("path")?;
            write_key(config, path, argument("value")?, logger)
                .map_err(|e| update_error(e, path))?;
            Change::Edited
        }
        _ => return Err(Raised::other("KeyError", row.2)),
    };
    match change {
        Change::Saved => *pending = false,
        Change::Edited => *pending |= config.settings_generation() != generation,
        Change::Read => {}
    }
    let encoded = config.to_json_data().map_err(unexpected)?;
    response(&redact(&encoded).map_err(config_error).map_err(unexpected)?)
}
