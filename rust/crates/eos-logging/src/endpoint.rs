//! server/eos.py:fastapi_logging_get_log.

use std::io;
use std::os::fd::AsRawFd;
use std::path::Path;

use eos_config::config::ConfigEos;
use eos_core::logread::{self, JsonEntry, JsonLoads, LoneSurrogate, ReadError, ReadOptions};
use eos_core::pathlib::{Fs, PyPath};
use eos_coremodel::pyjson;
use eos_http::app::{HandlerResult, Reply};
use eos_http::eosroutes::RouteRow;
use eos_http::params::{Arguments, Default as ParamDefault, Location, Param, Signature};
use eos_http::problem::{EosProblem, Exception, Raised, render_json};
use eos_http::request::Request;
use eos_http::response::Response;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{Int, Value};
use eos_time::datetimeutil::Input;
use eos_time::error::{Kind, PyError};

use crate::{file_path, files};

fn failed() -> Raised {
    Raised::other("RuntimeError", "Could not read the EOS log")
}

fn bad_value(detail: &str) -> Raised {
    EosProblem::new(400, "Error on log retrieval", detail).into()
}

fn arguments(row: &RouteRow, request: &Request) -> Result<Arguments, Raised> {
    let mut signature = Signature::new(row.1);
    for (name, ty, default) in [
        ("limit", Type::Int, Value::from(100)),
        ("level", Type::optional(Type::Str), Value::None),
        ("contains", Type::optional(Type::Str), Value::None),
        ("from_time", Type::optional(Type::Str), Value::None),
        ("to_time", Type::optional(Type::Str), Value::None),
        ("tail", Type::Bool, Value::Bool(false)),
    ] {
        let param = Param::new(Location::Query, name, &ty, ParamDefault::Value(default))
            .map_err(|_| failed())?;
        signature = signature.param(param);
    }
    signature.solve(request)
}

fn options<'a>(args: &'a Arguments, timezone: Option<&'a str>) -> ReadOptions<'a> {
    let text = |name| args.get(name).and_then(Value::as_str_like);
    ReadOptions {
        limit: match args.get("limit") {
            Some(Value::Int(Int::Small(i))) => *i,
            // Int::Big never fits in i64. Only the sign matters to either loop.
            Some(Value::Int(Int::Big(i))) if i < &0.into() => i64::MIN,
            Some(Value::Int(Int::Big(_))) => i64::MAX,
            _ => 100,
        },
        level: text("level"),
        contains: text("contains"),
        from_time: text("from_time"),
        to_time: text("to_time"),
        tail: matches!(args.get("tail"), Some(Value::Bool(true))),
        timezone,
    }
}

// logread collects the matching entries. Keep their compact JSON rather than
// retaining a full Pydantic tree for each line of a 100 MB log. Only the fields
// that Python's filters read are visible to them.
struct Entry {
    json: Result<Vec<u8>, Exception>,
    kind: &'static str,
    scalar: Option<Input>,
    fields: Vec<(&'static str, Entry)>,
}

/// The keys the filters read of the dict at `key`.
fn members(key: &str) -> &'static [&'static str] {
    match key {
        "" => &["record", "level", "message", "time"],
        "record" => &["level", "message", "time"],
        "level" => &["name"],
        "time" => &["timestamp"],
        _ => &[],
    }
}

impl Entry {
    fn project(value: &Value, key: &str) -> Self {
        let mut fields = Vec::new();
        let (kind, scalar) = match value {
            Value::Dict(dict) => {
                for &member in members(key) {
                    if let Some(item) = dict.get_str(member) {
                        fields.push((member, Self::project(item, member)));
                    }
                }
                ("dict", None)
            }
            Value::Bool(b) => ("bool", Some(Input::Bool(*b))),
            Value::Int(Int::Small(i)) => ("int", Some(Input::Int(*i))),
            Value::Int(Int::Big(i)) => ("int", i.to_string().parse().ok().map(Input::Float)),
            Value::Float(x) => ("float", Some(Input::Float(*x))),
            Value::List(_) => ("list", None),
            Value::Str(text) => ("str", Some(Input::Str(text.clone()))),
            _ => ("NoneType", Some(Input::None)),
        };
        Self {
            json: Ok(Vec::new()),
            kind,
            scalar,
            fields,
        }
    }
}

impl JsonEntry for Entry {
    fn type_name(&self) -> &'static str {
        self.kind
    }
    fn as_str(&self) -> Option<Result<&str, LoneSurrogate>> {
        match &self.scalar {
            Some(Input::Str(text)) => Some(Ok(text)),
            _ => None,
        }
    }
    fn get(&self, key: &str) -> Option<Option<&Self>> {
        (self.kind == "dict").then(|| self.fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v))
    }
    fn scalar(&self) -> Option<Input> {
        self.scalar.clone()
    }
    fn accept(&mut self) {
        // Only the JSON is needed from now on.
        self.fields = Vec::new();
    }
}

struct Lines {
    flat: bool,
    component: Option<String>,
}

impl JsonLoads for Lines {
    type Value = Entry;

    fn loads(&mut self, line: &str) -> Result<Option<Entry>, ReadError> {
        let value = match pyjson::loads(line) {
            Ok(value) => value,
            Err(error) => {
                return match error.class {
                    "JSONDecodeError" => Ok(None),
                    "ValueError" => Err(PyError::value(error.message).into()),
                    "RecursionError" => Err(ReadError::Recursion(error.message)),
                    _ => Err(PyError::new(Kind::RuntimeError, "Invalid log data").into()),
                };
            }
        };
        if let Some(component) = &self.component {
            let record = match &value {
                Value::Dict(outer) => outer.get_str("record").unwrap_or(&value),
                _ => &value,
            };
            if !matches!(record,Value::Dict(d) if d.get_str("name").and_then(Value::as_str_like)==Some(component.as_str()))
            {
                return Ok(None);
            }
        }
        let mut entry = Entry::project(&value, "");
        // JSONResponse rejects non-finite floats only if the entry survives filtering.
        entry.json = match flat(&value) {
            Some(record) if self.flat => render_json(&record),
            _ => render_json(&value),
        };
        Ok(Some(entry))
    }
}

/// The record of a line of the file sink with its time as an ISO 8601 text (`view=flat`).
fn flat(line: &Value) -> Option<Value> {
    let Value::Dict(line) = line else {
        return None;
    };
    let Value::Dict(record) = line.get_str("record")? else {
        return None;
    };
    let mut record = record.clone();
    if let Some(Value::Dict(time)) = record.get_str("time")
        && let Some(Value::Float(stamp)) = time.get_str("timestamp")
        && let Ok(time) = eos_time::datetimeutil::from_timestamp(
            eos_time::timedelta::Num::Float(*stamp),
            &eos_time::tz::TzArg::Name("UTC".into()),
        )
        && let Ok(iso) = time.to_iso8601_string()
    {
        record.insert("time".into(), Value::Str(iso));
    }
    Some(Value::Dict(record))
}

// The matching entries stay in memory. A log file of the server is rotated at
// ROTATION, counted in characters: one multibyte line may cross it.
const MAX_BYTES: u64 = files::ROTATION + logread::MAX_LINE as u64;

/// GET `/v1/logging/log`. The path is computed even while the file sink is off.
///
/// # Errors
///
/// Query validation uses the HTTP layer's 422 handler. As in EOS, a missing file is a 404
/// problem and a ValueError a 400 one. Other faults reach the unexpected-exception handler.
pub fn handle(row: &RouteRow, request: Request, config: &ConfigEos) -> HandlerResult {
    if row.2 != "fastapi_logging_get_log" {
        return Err(failed());
    }
    let args = arguments(row, &request)?;
    let timezone = config
        .get_nested_value("general/timezone")
        .map_err(|_| failed())?;
    let options = options(&args, timezone.as_str_like());
    let path = file_path(config).ok_or_else(|| bad_value("Log file path is not configured"))?;
    let file =
        files::open(Path::new(path.as_os_str()), false).map_err(|error| match error.kind() {
            io::ErrorKind::NotFound => {
                EosProblem::new(404, "Log file not found", "Log file not found").into()
            }
            _ => failed(),
        })?;
    if file.metadata().map_err(|_| failed())?.len() > MAX_BYTES {
        return Err(failed());
    }
    // Reopen the checked inode, even if a concurrent rotation replaces eos.log.
    let pinned = PyPath::new(format!("/proc/self/fd/{}", file.as_raw_fd()));
    let entries = logread::read_file_log(
        &Fs::new(config.cwd()),
        &pinned,
        &options,
        &mut Lines {
            flat: request.query_param("view").as_deref() == Some("flat"),
            component: request.query_param("component"),
        },
    )
    .map_err(|error| match error {
        ReadError::Py(error) if error.is_value_error() => bad_value(&error.message),
        _ => failed(),
    })?;
    let mut body = vec![b'['];
    for entry in entries {
        if body.len() > 1 {
            body.push(b',');
        }
        body.extend(entry.json.map_err(|error| bad_value(&error.message))?);
    }
    body.push(b']');
    Ok(Reply::Response(Response::json_bytes(200, body, &[])))
}
