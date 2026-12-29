//! Configuration endpoints of `server/eos.py`. Validation precedes mutation,
//! and masked settings are omitted from writes so their sources are preserved.

use std::sync::OnceLock;

use eos_commonsettings::optimization::{client_optimization_settings, planning_setting_path};
use eos_config::base::attr;
use eos_config::config::ConfigEos;
use eos_config::error::{Error, class_of, is_value_error, raised, validation_text, value_error};
use eos_coremodel::pyjson::{DumpsOptions, dumps};
use eos_http::app::{HandlerResult, Reply};
use eos_http::body::json_loads;
use eos_http::encode::json_response;
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Default as ParamDefault, Location, Param, Signature};
use eos_http::problem::{EosProblem, Raised};
use eos_http::request::Request;
use eos_pydantic::model::{model_validate, setattr};
use eos_pydantic::schema::Type;
use eos_pydantic::serialize::{DumpOptions, model_dump};
use eos_pydantic::value::{Dict, Value, py_eq};
use sha2::{Digest, Sha256};

use crate::secrets::{is_masked, is_secret_key, mask_value, redact, strip_masked};

fn unexpected(error: Error) -> Raised {
    Raised::other(class_of(&error), &error.to_string())
}

fn config_error(error: crate::Error) -> Error {
    raised(error.class, error.message)
}

/// `REJECTED_SETTING_ERRORS`: the configuration rejects a value that a client sent with one
/// of these exceptions. Any other exception means that EOS failed.
fn is_rejection(error: &Error) -> bool {
    is_value_error(error)
        || matches!(
            class_of(error),
            "KeyError" | "IndexError" | "TypeError" | "AttributeError"
        )
}

/// `_config_path_detail`: the path first, an empty path gives the message alone.
fn path_detail(path: &str, message: &str) -> String {
    if path.is_empty() {
        message.to_owned()
    } else {
        format!("{path}: {message}")
    }
}

/// `_config_update_error` deliberately excludes rejected input and context. An exception
/// that rejects no setting is the internal error it is.
fn update_error(error: Error, path: &str) -> Raised {
    if !is_rejection(&error) {
        return unexpected(error);
    }
    let detail = match error {
        Error::Validation(validation) => validation_text(&validation, "\n"),
        Error::Raised(e) => e.message,
    };
    EosProblem::new(
        400,
        "Error on update of configuration",
        &path_detail(path, &detail),
    )
    .into()
}

/// `_ETAG_KEY`: the key of the entity tags, valid only while this server runs.
///
/// # Errors
///
/// The `OSError` of a system without random bytes.
fn etag_key() -> Result<&'static [u8; 32], Error> {
    use std::io::Read;
    static KEY: OnceLock<[u8; 32]> = OnceLock::new();
    if let Some(key) = KEY.get() {
        return Ok(key);
    }
    let mut key = [0; 32];
    std::fs::File::open("/dev/urandom")
        .and_then(|mut file| file.read_exact(&mut key))
        .map_err(|e| eos_config::error::os_error(&e, "/dev/urandom"))?;
    Ok(KEY.get_or_init(|| key))
}

/// `hmac.new(key, message, hashlib.sha256).hexdigest()` for a key shorter than a block.
fn hmac_sha256(key: &[u8; 32], message: &[u8]) -> String {
    let pad = |byte: u8| {
        let mut block = [byte; 64];
        for (padded, key) in block.iter_mut().zip(key) {
            *padded ^= key;
        }
        block
    };
    let inner = Sha256::new()
        .chain_update(pad(0x36))
        .chain_update(message)
        .finalize();
    let outer = Sha256::new()
        .chain_update(pad(0x5c))
        .chain_update(inner)
        .finalize();
    outer.iter().map(|byte| format!("{byte:02x}")).collect()
}

/// `_config_value_etag(path, encoded)`: the entity tag of an encoded, unmasked value, so a
/// changed secret changes it. The path is part of it: comparing the tags of a guess and of a
/// masked secret tells nothing.
fn value_etag(path: &str, encoded: &Value) -> Result<String, Error> {
    let options = DumpsOptions {
        separators: Some((",".into(), ":".into())),
        sort_keys: true,
        ..DumpsOptions::default()
    };
    let text = dumps(encoded, &options).map_err(|e| eos_config::error::from_core(&e))?;
    let tagged = format!("{}\0{text}", planning_setting_path(path.trim_matches('/')));
    Ok(format!(
        "\"{}\"",
        hmac_sha256(etag_key()?, tagged.as_bytes())
    ))
}

/// `_check_config_precondition(path, if_match)`: 412 if the value is not the one the client
/// read.
fn check_precondition(config: &ConfigEos, path: &str, if_match: &str) -> Result<(), Raised> {
    let current = config
        .get_nested_value(path)
        .and_then(|value| config.value_json_data(&value))
        .and_then(|value| value_etag(path, &value));
    let current = match current {
        Ok(tag) => Some(tag),
        // No value there any more: it is not the one read.
        Err(error) if is_rejection(&error) && class_of(&error) != "TypeError" => None,
        Err(error) => return Err(unexpected(error)),
    };
    let matches = current.is_some_and(|current| {
        if_match
            .split(',')
            .map(str::trim)
            .any(|tag| tag == "*" || tag == current)
    });
    if matches {
        return Ok(());
    }
    Err(EosProblem::new(
        412,
        "Configuration changed meanwhile",
        &format!("{path} was changed after it was read; read it again and repeat the change."),
    )
    .into())
}

/// Our own header. An answer with the whole configuration names the settings it shows, also a
/// change of a hidden secret. A request that writes sends it back to write only while these
/// settings are in effect. The key of the tag is of this process: none is valid after a restart.
/// The part before the dash names the process: only tags of the same one can be compared.
const SETTINGS_TAG: &str = "x-wattwerk-settings";

fn settings_tag(config: &ConfigEos) -> Result<Option<String>, Raised> {
    let Some(settings) = config.in_effect() else {
        return Ok(None);
    };
    // No path has a NUL, so this is never the tag of a value.
    let tagged = format!("\0settings\0{settings}");
    let key = etag_key().map_err(unexpected)?;
    let process = hmac_sha256(key, b"\0process\0");
    let settings = hmac_sha256(key, tagged.as_bytes());
    Ok(Some(format!("{}-{settings}", &process[..16])))
}

/// 412 if other settings are in effect than those the client names. The worker runs nothing
/// between this check and the write.
fn check_settings(config: &ConfigEos, request: &Request) -> Result<(), Raised> {
    let Some(expected) = request.header(SETTINGS_TAG) else {
        return Ok(());
    };
    if settings_tag(config)?.is_some_and(|tag| tag == expected) {
        return Ok(());
    }
    Err(EosProblem::new(
        412,
        "Settings changed meanwhile",
        "The settings were changed after they were read; read them again and repeat the change.",
    )
    .into())
}

fn read_key(config: &ConfigEos, path: &str) -> HandlerResult {
    let value = config.get_nested_value(path).map_err(|error| {
        let status = match class_of(&error) {
            "KeyError" => 404,
            "TypeError" => return unexpected(error),
            _ if is_rejection(&error) => 400,
            _ => return unexpected(error),
        };
        EosProblem::new(
            status,
            "Error on config value retrieval",
            &path_detail(path, &error.to_string()),
        )
        .into()
    })?;
    let encoded = config.value_json_data(&value).map_err(unexpected)?;
    let key = path
        .trim_matches('/')
        .rsplit('/')
        .next()
        .unwrap_or_default();
    let shown = if is_secret_key(key) && !matches!(encoded, Value::Dict(_) | Value::List(_)) {
        mask_value(key, &encoded)
    } else {
        redact(&encoded).map_err(config_error).map_err(unexpected)?
    };
    let mut answer = json_response(200, &shown)?;
    let tag = value_etag(path, &encoded).map_err(unexpected)?;
    answer.headers.push(("etag".to_owned(), tag.into_bytes()));
    Ok(Reply::Response(answer))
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
                signature = signature.param(param(
                    Location::Header,
                    "if_match",
                    &Type::optional(Type::Str),
                    ParamDefault::Value(Value::None),
                )?);
            }
        }
        _ => (),
    }
    config.scoped(|| signature.solve(request))
}

/// Dispatch the configuration operations on the worker's active configuration.
///
/// # Errors
///
/// Returns request validation errors, EOS problem details or an internal error
/// for an unexpected filesystem or configuration failure.
pub fn handle(row: &RouteRow, request: Request, config: &mut ConfigEos) -> HandlerResult {
    handle_with_logger(row, request, config, None)
}

pub(crate) fn handle_with_logger(
    row: &RouteRow,
    request: Request,
    config: &mut ConfigEos,
    logger: Option<&eos_logging::Logger>,
) -> HandlerResult {
    let args = arguments(row, &request, config)?;
    if row.0 != "GET" {
        check_settings(config, &request)?;
    }
    let argument = |name| {
        args.get(name)
            .ok_or_else(|| Raised::other("KeyError", name))
    };
    let text = |name| {
        argument(name)?
            .as_str_like()
            .ok_or_else(|| Raised::other("TypeError", name))
    };
    match row.2 {
        "fastapi_config_backup_get" => {
            return Ok(Reply::Content(Value::Dict(
                config.verified_backups().map_err(unexpected)?,
            )));
        }
        "fastapi_config_reset_post" => {
            config.reset_settings().map_err(|e| update_error(e, ""))?;
        }
        "fastapi_config_revert_put" => {
            config
                .revert_settings(text("backup_id")?)
                .map_err(|e| match class_of(&e) {
                    "FileNotFoundError" => {
                        EosProblem::new(404, "Configuration backup not found", &e.to_string())
                            .into()
                    }
                    _ => update_error(e, ""),
                })?;
        }
        "fastapi_config_file_put" => {
            if let Some(reason) = config.planning_block() {
                return Err(EosProblem::new(409, "Configuration not saved", reason).into());
            }
            config.to_config_file().map_err(unexpected)?;
        }
        "fastapi_config_get" => (),
        "fastapi_config_put" => {
            write_settings(config, argument("settings")?, &request)
                .map_err(|e| update_error(e, ""))?;
        }
        "fastapi_config_readiness_get" => {
            return Ok(Reply::Content(config.readiness().map_err(unexpected)?));
        }
        "fastapi_config_get_key" => return read_key(config, text("path")?),
        "fastapi_config_put_key" => {
            let path = text("path")?;
            if let Some(if_match) = argument("if_match")?.as_str_like() {
                check_precondition(config, path, if_match)?;
            }
            write_key(config, path, argument("value")?, logger)
                .map_err(|e| update_error(e, path))?;
        }
        _ => return Err(Raised::other("KeyError", row.2)),
    }
    let encoded = config.to_json_data().map_err(unexpected)?;
    let shown = redact(&encoded).map_err(config_error).map_err(unexpected)?;
    let mut answer = json_response(200, &shown)?;
    if let Some(tag) = settings_tag(config)? {
        answer
            .headers
            .push((SETTINGS_TAG.to_owned(), tag.into_bytes()));
    }
    Ok(Reply::Response(answer))
}
