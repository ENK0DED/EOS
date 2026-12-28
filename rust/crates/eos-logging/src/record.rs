//! Loguru record construction and JSON serialization for core/logging.py.
//! Reduce untrusted events to known labels before creating *any* record fields.

use std::borrow::Cow;
use std::panic::Location;
use std::path::Path;
use std::time::Instant;

use eos_core::logging::INTERCEPT_EXTRA;
use eos_core::loguru::{self, ExtraValue, Record};
use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_http::log::{Level, LogRecord};
use eos_pydantic::value::{Dict, Value};
use eos_time::datetime::DateTime;
use eos_time::timedelta::TimeDelta;
use eos_time::tz::TzArg;

use crate::Error;
use crate::privacy::Known;

pub(crate) fn exception_summary(class: &str) -> &'static str {
    match class {
        "RequestValidationError" => "Request validation failed",
        "ResponseValidationError" => "Response validation failed",
        "EOSProblem" => "EOS request failed",
        "HTTPException" => "HTTP request failed",
        _ => "Unhandled application exception",
    }
}

pub(crate) fn http_summary(record: &LogRecord) -> (&'static str, Cow<'static, str>) {
    let source = match record.logger {
        "uvicorn.access" => return ("uvicorn.access", access(&record.message)),
        "uvicorn.error" => "uvicorn.error",
        "asyncio" => "asyncio",
        _ => "loguru",
    };
    let message = if record.message.starts_with("RetentionManager:") {
        if record.exception.is_some() {
            "Retention job failed"
        } else {
            "Retention manager activity"
        }
    } else if let Some((class, _)) = &record.exception {
        exception_summary(class)
    } else {
        [
            "Home Assistant entity update failed",
            "Legacy Home Assistant measurement key",
            "Selected prediction provider failed",
            "Forced update of disabled prediction provider failed",
            "Optimization notification failed.",
            "Optimization notification works again.",
            "Waiting for application startup.",
            "Application startup complete.",
            "Application startup failed. Exiting.",
            "Waiting for application shutdown.",
            "Application shutdown complete.",
            "Application shutdown failed. Exiting.",
            "Invalid HTTP request received.",
            "Unsupported upgrade request.",
        ]
        .into_iter()
        .find(|&label| label == record.message)
        .unwrap_or("HTTP server event")
    };
    (source, Cow::Borrowed(message))
}

// wire::access_line includes the forwarded host, path and raw query. Keep only
// an ordinary HTTP verb and the final numeric response status.
fn access(line: &str) -> Cow<'static, str> {
    let method = line
        .split_once(" - \"")
        .and_then(|(_, rest)| rest.split_once(' '))
        .map(|(verb, _)| verb);
    let status = line
        .rsplit_once("\" ")
        .and_then(|(_, s)| s.parse::<u16>().ok());
    match (method, status) {
        (
            Some(verb @ ("GET" | "HEAD" | "POST" | "PUT" | "DELETE" | "OPTIONS" | "PATCH")),
            Some(code @ 100..=599),
        ) => Cow::Owned(format!("{verb} request - HTTP {code}")),
        _ => Cow::Borrowed("HTTP request"),
    }
}

pub(crate) fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "DEBUG",
        Level::Info => "INFO",
        Level::Warning => "WARNING",
        Level::Error => "ERROR",
    }
}

/// The longest message that is written, in bytes. A line of the log file holds a message
/// three times, and a byte takes at most six in JSON: the log endpoint reads lines up to
/// `logread::MAX_LINE` (1 MiB).
pub(crate) const MAX_MESSAGE: usize = 32 * 1024;

/// The record as the outputs get it: without what is private, and of a bounded length.
///
/// Cut last, or a cut could leave a part of a secret that no rule knows.
pub(crate) fn for_outputs(mut record: Record, known: &Known) -> Record {
    let mut text = known.clean(&record.message).into_owned();
    if text.len() > MAX_MESSAGE {
        let length = text.len();
        text.truncate(text.floor_char_boundary(MAX_MESSAGE));
        text.push_str(&format!("... ({length} bytes)"));
    }
    record.template.clone_from(&text);
    record.message = text;
    record
}

/// The record of a message of a library crate, with the module names of the reference.
pub(crate) fn library(started: Instant, message: &eos_log::Record<'_>) -> Result<Record, Error> {
    let mut record = build_at(
        started,
        message.level.name(),
        message.module,
        message.message,
        message.location,
    )?;
    let module = message.module.rsplit('.').next().unwrap_or(message.module);
    record.name = Some(format!("akkudoktoreos.{}", message.module));
    record.function = module.into();
    record.module = module.into();
    Ok(record)
}

#[track_caller]
pub(crate) fn build(
    started: Instant,
    level: &'static str,
    source: &'static str,
    message: &str,
) -> Result<Record, Error> {
    build_at(started, level, source, message, Location::caller())
}

fn build_at(
    started: Instant,
    level: &'static str,
    source: &'static str,
    message: &str,
    caller: &Location<'_>,
) -> Result<Record, Error> {
    let mut extra = Vec::new();
    if matches!(source, "uvicorn.access" | "uvicorn.error" | "asyncio") {
        let (key, value) = INTERCEPT_EXTRA;
        extra.push((key.into(), ExtraValue::Str(value.into())));
    }
    let file = Path::new(caller.file())
        .file_name()
        .and_then(|s| s.to_str())
        .unwrap_or("server");
    let thread_id = std::fs::read_link("/proc/thread-self")
        .ok()
        .and_then(|path| path.file_name()?.to_str()?.parse().ok())
        .unwrap_or_else(|| std::process::id().into());
    Ok(Record {
        elapsed: TimeDelta::from_microseconds(started.elapsed().as_micros() as i128)
            .map_err(|_| Error::Write)?,
        extra,
        file_name: file.into(),
        file_path: file.into(),
        function: source.into(),
        level: loguru::level_by_name(level).map_err(|_| Error::Write)?,
        line: caller.line().into(),
        message: message.into(),
        module: source.into(),
        name: Some(source.into()),
        process_id: std::process::id().into(),
        process_name: "wattwerk".into(),
        template: message.into(),
        thread_id,
        thread_name: if thread_id == i64::from(std::process::id()) {
            "MainThread"
        } else {
            "worker"
        }
        .into(),
        time: DateTime::now(&TzArg::Local).map_err(|_| Error::Write)?,
    })
}

fn object<const N: usize>(fields: [(&str, Value); N]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        fields
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

/// The ordered dictionary that loguru passes to json.dumps(ensure_ascii=False).
pub(crate) fn json_line(record: &Record) -> Result<String, Error> {
    let s = loguru::serialize(record).map_err(|_| Error::Write)?;
    let extra = s
        .extra
        .into_iter()
        .map(|(key, value)| {
            let value = match value {
                ExtraValue::None => Value::None,
                ExtraValue::Bool(b) => b.into(),
                ExtraValue::Int(i) => i.into(),
                ExtraValue::Float(f) => f.into(),
                ExtraValue::Str(s) => s.into(),
            };
            (key, value)
        })
        .collect();
    let fields = object([
        (
            "elapsed",
            object([
                ("repr", s.elapsed_repr.into()),
                ("seconds", s.elapsed_seconds.into()),
            ]),
        ),
        ("exception", Value::None),
        ("extra", Value::Dict(Dict::from_str_pairs(extra))),
        (
            "file",
            object([("name", s.file_name.into()), ("path", s.file_path.into())]),
        ),
        ("function", s.function.into()),
        (
            "level",
            object([
                ("icon", s.level_icon.into()),
                ("name", s.level_name.into()),
                ("no", s.level_no.into()),
            ]),
        ),
        ("line", s.line.into()),
        ("message", s.message.into()),
        ("module", s.module.into()),
        ("name", s.name.map_or(Value::None, Value::from)),
        (
            "process",
            object([("id", s.process_id.into()), ("name", s.process_name.into())]),
        ),
        ("template", s.template.into()),
        (
            "thread",
            object([("id", s.thread_id.into()), ("name", s.thread_name.into())]),
        ),
        (
            "time",
            object([
                ("repr", s.time_repr.into()),
                ("timestamp", s.time_timestamp.into()),
            ]),
        ),
    ]);
    let output = object([("text", s.text.into()), ("record", fields)]);
    let options = DumpsOptions {
        ensure_ascii: false,
        ..DumpsOptions::default()
    };
    let mut json = pyjson::dumps(&output, &options).map_err(|_| Error::Write)?;
    json.push('\n');
    Ok(json)
}
