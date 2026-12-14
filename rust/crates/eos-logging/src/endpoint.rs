//! server/eos.py:fastapi_logging_get_log.

use std::io::Read;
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
use eos_time::error::{Kind, PyError};

use crate::{file_path, files};

fn failed() -> Raised {
    Raised::other("RuntimeError", "Could not read the EOS log")
}

fn bad_value(detail: &str) -> Raised {
    let mut problem = EosProblem::new(400, "Error on log retrieval", detail);
    problem.cause = Some(Exception::new("ValueError", "Invalid log request or data"));
    problem.into()
}

fn arguments(row: &RouteRow, request: &Request) -> Result<Arguments, Raised> {
    let mut signature = Signature::new(row.1);
    for (name, ty, default) in [
        ("limit", Type::Int, Value::from(100)),
        ("level", Type::optional(Type::Str), Value::None),
        ("contains", Type::optional(Type::Str), Value::None),
        ("regex", Type::optional(Type::Str), Value::None),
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

fn options(args: &Arguments) -> ReadOptions<'_> {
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
        regex: text("regex"),
        from_time: text("from_time"),
        to_time: text("to_time"),
        tail: matches!(args.get("tail"), Some(Value::Bool(true))),
    }
}

// logread collects the matching entries. Keep their compact JSON rather than
// retaining a full Pydantic tree for each line of a 100 MB log. Only the three
// top-level fields below and level.name are visible to Python's filters.
struct Entry {
    json: Result<Vec<u8>, Exception>,
    kind: &'static str,
    text: Option<String>,
    fields: Vec<(&'static str, Entry)>,
}

impl Entry {
    fn project(value: &Value, keys: &[&'static str]) -> Self {
        let mut fields = Vec::new();
        let kind = match value {
            Value::Dict(dict) => {
                for &key in keys {
                    if let Some(item) = dict.get_str(key) {
                        let children: &[&str] = if key == "level" { &["name"] } else { &[] };
                        fields.push((key, Self::project(item, children)));
                    }
                }
                "dict"
            }
            Value::Bool(_) => "bool",
            Value::Int(_) => "int",
            Value::Float(_) => "float",
            Value::List(_) => "list",
            Value::Str(_) => "str",
            _ => "NoneType",
        };
        Self {
            json: Ok(Vec::new()),
            kind,
            text: value.as_str_like().map(str::to_owned),
            fields,
        }
    }
}

impl JsonEntry for Entry {
    fn type_name(&self) -> &'static str {
        self.kind
    }
    fn as_str(&self) -> Option<Result<&str, LoneSurrogate>> {
        self.text.as_deref().map(Ok)
    }
    fn get(&self, key: &str) -> Option<Option<&Self>> {
        (self.kind == "dict").then(|| self.fields.iter().find(|(k, _)| *k == key).map(|(_, v)| v))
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
        let mut flat;
        let searchable = if let Value::Dict(outer) = &value
            && let Some(Value::Dict(record)) = outer.get_str("record")
        {
            flat = record.clone();
            if let Some(Value::Dict(time)) = record.get_str("time")
                && let Some(Value::Float(stamp)) = time.get_str("timestamp")
                && let Ok(dt) = eos_time::datetimeutil::from_timestamp(
                    eos_time::timedelta::Num::Float(*stamp),
                    &eos_time::tz::TzArg::Name("UTC".into()),
                )
                && let Ok(iso) = dt.to_iso8601_string()
            {
                flat.insert("time".into(), Value::Str(iso));
            }
            &Value::Dict(flat)
        } else {
            &value
        };
        if let Some(component) = &self.component
            && !matches!(searchable,Value::Dict(d) if d.get_str("name").and_then(Value::as_str_like)==Some(component.as_str()))
        {
            return Ok(None);
        }
        let mut entry = Entry::project(searchable, &["level", "message", "time"]);
        // JSONResponse rejects non-finite floats only if the entry survives filtering.
        entry.json = render_json(if self.flat { searchable } else { &value });
        Ok(Some(entry))
    }
}

// The core reader builds readlines() before filtering. Cap both the bytes and
// the number of short/blank lines before it expands them into owned strings.
// Rotation counts the final message in characters. Allow one multibyte line
// to cross the byte threshold until the next write.
const MAX_LINE: u64 = 1024 * 1024;
const MAX_BYTES: u64 = files::ROTATION + MAX_LINE;

fn check_size(file: &mut std::fs::File) -> Result<(), Raised> {
    if file.metadata().map_err(|_| failed())?.len() > MAX_BYTES {
        return Err(failed());
    }
    let mut bytes = 0;
    let mut lines = 0;
    let mut length = 0;
    let mut buffer = [0; 16 * 1024];
    loop {
        let count = file.read(&mut buffer).map_err(|_| failed())?;
        if count == 0 {
            return Ok(());
        }
        bytes += count as u64;
        if bytes > MAX_BYTES {
            return Err(failed());
        }
        for &byte in &buffer[..count] {
            if matches!(byte, b'\r' | b'\n') {
                lines += 1;
                if lines > 500_000 {
                    return Err(failed());
                }
                length = 0;
            } else {
                length += 1;
                if length > MAX_LINE {
                    return Err(failed());
                }
            }
        }
    }
}

/// GET `/v1/logging/log`. The path is computed even while the file sink is off.
///
/// # Errors
///
/// Query validation uses the HTTP layer's 422 handler. As in EOS, only
/// ValueError becomes a 400 problem. Unsupported searches return 400. Missing files reach the
/// unexpected-exception handler.
pub fn handle(row: &RouteRow, request: Request, config: &ConfigEos) -> HandlerResult {
    if row.2 != "fastapi_logging_get_log" {
        return Err(failed());
    }
    let args = arguments(row, &request)?;
    let options = options(&args);
    let path = file_path(config).ok_or_else(|| bad_value("Log file path is not configured"))?;
    let mut file = files::open(Path::new(path.as_os_str()), false).map_err(|_| failed())?;
    if options.regex.is_some_and(|pattern| pattern.len() > 4096) {
        return Err(bad_value("Search patterns allow up to 4096 bytes."));
    }
    check_size(&mut file)?;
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
        ReadError::Py(error)
            if error.kind == Kind::NotImplementedError
                && options.regex.is_some()
                && request.query_param("view").as_deref() == Some("flat") =>
        {
            bad_value("Unsupported search pattern. Use plain text or alternatives separated by |.")
        }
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
