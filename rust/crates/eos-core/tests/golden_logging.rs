//! Replays the golden cases of `akkudoktoreos.core.logging` and `logabc`
//! (`parity/targets/corelogging.py`).
//!
//! `read_file_log` reads JSON through a seam; here [`Table`] answers `json.loads` from the
//! table the recorder took of the reference's own `json.loads` (every line it got and what
//! it returned), and the replay compares the lines the port asked for with that table.

mod common;

use std::fs;
use std::os::unix::fs::PermissionsExt;

use common::{build, in_folder};
use eos_core::logging::{
    self as eoslog, FILE_RETENTION, FILE_ROTATION, HandlerIds, LOGGING_LEVELS, LoguruControl,
    REDIRECTED_LOGGERS, StdRecord, TrackedLogging,
};
use eos_core::logread::{self, JsonEntry, JsonLoads, LoneSurrogate, ReadError, ReadOptions};
use eos_core::loguru::{self, ExtraValue, LevelArg, Record, Serialized};
use eos_core::pathlib::{Fs, PyPath};
use eos_parity::{Call, Case, Error, Map, PyException, Report, Value};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::datetimeutil::Input;
use eos_time::error::{Kind, PyError, PyResult};
use eos_time::pyint::BigInt;
use eos_time::timedelta::{Num, TimeDelta};
use eos_time::tz;

/// The recorder's `_LONG`: a relative path of 4084 bytes.
fn long_path() -> String {
    format!("{}file", "x/".repeat(2040))
}

fn value_error(e: &PyError) -> Error {
    Error::Value(e.to_string())
}

fn optional_str(value: &Value) -> Result<Option<String>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(value.as_str()?.to_owned()))
    }
}

fn optional_i64(value: &Value) -> Result<Option<i64>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        Ok(Some(value.as_i64()?))
    }
}

fn text_or_null(value: Option<&str>) -> Value {
    value.map_or(Value::Null, Value::from)
}

fn error_value(e: &PyError) -> Value {
    Value::list([Value::from(e.kind.name()), Value::from(e.message.as_str())])
}

// ------------------------------------------------------------------------- loguru lines

fn level_arg(value: &Value) -> Result<LevelArg<'_>, Error> {
    match value {
        Value::Int(no) => Ok(LevelArg::No(*no)),
        other => Ok(LevelArg::Name(other.as_str()?)),
    }
}

/// `_record_patch` of the recorder: the fields of a record from data.
fn record(data: &Value, level: loguru::Level) -> Result<Record, Error> {
    let time = data.get("time")?.as_list()?;
    let f: Vec<i64> = time[..8]
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    let n = Naive::new(f[0], f[1], f[2], f[3], f[4], f[5], f[6]).map_err(|e| value_error(&e))?;
    let offset = TimeDelta::from_microseconds(i128::from(f[7])).map_err(|e| value_error(&e))?;
    let zone = tz::std_timezone(offset, Some(time[8].as_str()?.to_owned()));
    let elapsed: Vec<i64> = data
        .get("elapsed")?
        .as_list()?
        .iter()
        .map(Value::as_i64)
        .collect::<Result<_, _>>()?;
    let elapsed = TimeDelta::new(
        Num::Int(elapsed[0]),
        Num::Int(elapsed[1]),
        Num::Int(elapsed[2]),
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
        Num::ZERO,
    )
    .map_err(|e| value_error(&e))?;
    let pair = |key: &str| -> Result<(Value, Value), Error> {
        let items = data.get(key)?.as_list()?;
        Ok((items[0].clone(), items[1].clone()))
    };
    let (file_name, file_path) = pair("file")?;
    let (process_id, process_name) = pair("process")?;
    let (thread_id, thread_name) = pair("thread")?;
    let mut extra = Vec::new();
    for (key, value) in data.get("extra")?.as_map()?.iter() {
        let value = match value {
            Value::Null => ExtraValue::None,
            Value::Bool(b) => ExtraValue::Bool(*b),
            Value::Int(i) => ExtraValue::Int(*i),
            Value::Float(x) => ExtraValue::Float(*x),
            Value::Str(s) => ExtraValue::Str(s.clone()),
            other => return Err(Error::Value(format!("extra {}", other.describe()))),
        };
        extra.push((key.clone(), value));
    }
    let text = |key: &str| -> Result<String, Error> { Ok(data.get(key)?.as_str()?.to_owned()) };
    Ok(Record {
        elapsed,
        extra,
        file_name: file_name.as_str()?.to_owned(),
        file_path: file_path.as_str()?.to_owned(),
        function: text("function")?,
        level,
        line: data.get("line")?.as_i64()?,
        message: text("message")?,
        module: text("module")?,
        name: optional_str(data.get("name")?)?,
        process_id: process_id.as_i64()?,
        process_name: process_name.as_str()?.to_owned(),
        template: text("template")?,
        thread_id: thread_id.as_i64()?,
        thread_name: thread_name.as_str()?.to_owned(),
        time: DateTime::new(n, 0, Some(zone), DtClass::Stdlib),
    })
}

fn extra_value(value: &ExtraValue) -> Value {
    match value {
        ExtraValue::None => Value::Null,
        ExtraValue::Bool(b) => Value::Bool(*b),
        ExtraValue::Int(i) => Value::Int(*i),
        ExtraValue::Float(x) => Value::Float(*x),
        ExtraValue::Str(s) => Value::from(s.as_str()),
    }
}

/// The dict `json.loads` reads back from the line of the serializing sink.
fn serialized_value(s: &Serialized) -> Value {
    let pair = |a: &str, x: Value, b: &str, y: Value| Value::map([(a, x), (b, y)]);
    let extra: Map = s
        .extra
        .iter()
        .map(|(key, value)| (key.clone(), extra_value(value)))
        .collect();
    let record = Value::map([
        (
            "elapsed",
            pair(
                "repr",
                Value::from(s.elapsed_repr.as_str()),
                "seconds",
                Value::Float(s.elapsed_seconds),
            ),
        ),
        ("exception", Value::Null),
        ("extra", Value::Map(extra)),
        (
            "file",
            pair(
                "name",
                Value::from(s.file_name.as_str()),
                "path",
                Value::from(s.file_path.as_str()),
            ),
        ),
        ("function", Value::from(s.function.as_str())),
        (
            "level",
            Value::map([
                ("icon", Value::from(s.level_icon.as_str())),
                ("name", Value::from(s.level_name.as_str())),
                ("no", Value::Int(s.level_no)),
            ]),
        ),
        ("line", Value::Int(s.line)),
        ("message", Value::from(s.message.as_str())),
        ("module", Value::from(s.module.as_str())),
        ("name", text_or_null(s.name.as_deref())),
        (
            "process",
            pair(
                "id",
                Value::Int(s.process_id),
                "name",
                Value::from(s.process_name.as_str()),
            ),
        ),
        ("template", Value::from(s.template.as_str())),
        (
            "thread",
            pair(
                "id",
                Value::Int(s.thread_id),
                "name",
                Value::from(s.thread_name.as_str()),
            ),
        ),
        (
            "time",
            pair(
                "repr",
                Value::from(s.time_repr.as_str()),
                "timestamp",
                Value::Float(s.time_timestamp),
            ),
        ),
    ]);
    Value::map([("text", Value::from(s.text.as_str())), ("record", record)])
}

#[test]
fn loguru_lines() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/loguru_lines")?.calls {
        let data = call.arg("record_data")?;
        let sink = loguru::sink_levelno(level_arg(call.arg("sink_level")?)?);
        let level = match loguru::record_level(level_arg(call.arg("level")?)?) {
            Ok(level) => level,
            Err(e) => {
                report.add(call.compare_raised(&e));
                continue;
            }
        };
        let sink = sink.map_err(|e| value_error(&e))?;
        let record = record(data, level)?;
        let line = |colorize: bool| -> Result<Value, Error> {
            let line =
                loguru::console_line(&record, sink, colorize).map_err(|e| value_error(&e))?;
            Ok(Value::from(line.unwrap_or_default()))
        };
        report.add(call.compare_result_entry("console", line(false)?));
        report.add(call.compare_result_entry("coloured", line(true)?));
        let serialized = loguru::serialize(&record).map_err(|e| value_error(&e))?;
        report.add(call.compare_result_entry("serialized", serialized_value(&serialized)));
        call.skip_result_entry(
            "serialized_text",
            "the JSON text of the line is json.dumps(serialized, ensure_ascii=False), not \
             written in this crate; `serialized` is what json.loads reads back from it",
        );
    }
    report.finish();
    Ok(())
}

// ------------------------------------------------------------------------- read_file_log

/// A JSON value as `json.loads` returns it, from the golden value the recorder wrote.
#[derive(Debug, Clone)]
enum Json {
    Null,
    Bool(bool),
    Int(i64),
    Float(f64),
    Str(String),
    /// A str with a lone surrogate, as its code points (`{"code_points": [...]}`).
    CodePoints(Vec<Value>),
    List(Vec<Json>),
    /// A chain of this many one-element lists around `[]` (`{"nested_lists": depth}`).
    NestedLists(i64),
    Dict(Vec<(String, Json)>),
}

impl Json {
    fn of(value: &Value) -> Result<Self, Error> {
        // The two forms of `_storable` in the recorder.
        if let Value::Map(map) = value
            && map.len() == 1
        {
            if let Some(points) = map.get("code_points") {
                return Ok(Json::CodePoints(points.as_list()?.to_vec()));
            }
            if let Some(depth) = map.get("nested_lists") {
                return Ok(Json::NestedLists(depth.as_i64()?));
            }
        }
        Ok(match value {
            Value::Null => Json::Null,
            Value::Bool(b) => Json::Bool(*b),
            Value::Int(i) => Json::Int(*i),
            Value::Float(x) => Json::Float(*x),
            Value::Str(s) => Json::Str(s.clone()),
            Value::List(items) => Json::List(items.iter().map(Json::of).collect::<Result<_, _>>()?),
            Value::Map(map) => Json::Dict(
                map.iter()
                    .map(|(k, v)| Ok((k.clone(), Json::of(v)?)))
                    .collect::<Result<_, Error>>()?,
            ),
            other => return Err(Error::Value(format!("json {}", other.describe()))),
        })
    }

    fn value(&self) -> Value {
        match self {
            Json::Null => Value::Null,
            Json::Bool(b) => Value::Bool(*b),
            Json::Int(i) => Value::Int(*i),
            Json::Float(x) => Value::Float(*x),
            Json::Str(s) => Value::from(s.as_str()),
            Json::CodePoints(points) => Value::map([("code_points", Value::List(points.clone()))]),
            Json::List(items) => Value::List(items.iter().map(Json::value).collect()),
            Json::NestedLists(depth) => Value::map([("nested_lists", Value::Int(*depth))]),
            Json::Dict(entries) => Value::Map(
                entries
                    .iter()
                    .map(|(k, v)| (k.clone(), v.value()))
                    .collect(),
            ),
        }
    }
}

impl JsonEntry for Json {
    fn type_name(&self) -> &'static str {
        match self {
            Json::Null => "NoneType",
            Json::Bool(_) => "bool",
            Json::Int(_) => "int",
            Json::Float(_) => "float",
            Json::Str(_) | Json::CodePoints(_) => "str",
            Json::List(_) | Json::NestedLists(_) => "list",
            Json::Dict(_) => "dict",
        }
    }

    fn as_str(&self) -> Option<Result<&str, LoneSurrogate>> {
        match self {
            Json::Str(s) => Some(Ok(s)),
            Json::CodePoints(_) => Some(Err(LoneSurrogate)),
            _ => None,
        }
    }

    fn get(&self, key: &str) -> Option<Option<&Self>> {
        match self {
            Json::Dict(entries) => Some(entries.iter().find(|(k, _)| k == key).map(|(_, v)| v)),
            _ => None,
        }
    }

    fn scalar(&self) -> Option<Input> {
        match self {
            Json::Null => Some(Input::None),
            Json::Bool(b) => Some(Input::Bool(*b)),
            Json::Int(i) => Some(Input::Int(*i)),
            Json::Float(x) => Some(Input::Float(*x)),
            Json::Str(s) => Some(Input::Str(s.clone())),
            Json::CodePoints(_) | Json::List(_) | Json::NestedLists(_) | Json::Dict(_) => None,
        }
    }
}

/// `json.loads` from the recorded table, in its order.
struct Table {
    rows: Vec<(String, Value)>,
    asked: Vec<Value>,
}

impl JsonLoads for Table {
    type Value = Json;

    fn loads(&mut self, line: &str) -> Result<Option<Json>, ReadError> {
        let runtime = |message: String| ReadError::Py(PyError::new(Kind::RuntimeError, message));
        let Some((expected, outcome)) = self.rows.get(self.asked.len()) else {
            return Err(runtime(format!(
                "json.loads of a line the reference did not read: {line:?}"
            )));
        };
        if expected != line {
            return Err(runtime(format!(
                "json.loads of {line:?} where the reference read {expected:?}"
            )));
        }
        self.asked
            .push(Value::list([Value::from(line), outcome.clone()]));
        let outcome = outcome.as_map().map_err(|e| runtime(e.to_string()))?;
        if let Some(value) = outcome.get("value") {
            return Json::of(value)
                .map(Some)
                .map_err(|e| runtime(e.to_string()));
        }
        if let Some(raised) = outcome.get("raised") {
            // The other exceptions of `json.loads`; the cases hold only `RecursionError`.
            let raised = raised.as_list().map_err(|e| runtime(e.to_string()))?;
            let text = |i: usize| raised.get(i).and_then(|v| v.as_str().ok());
            return Err(match (text(0), text(1)) {
                (Some("RecursionError"), Some(message)) => ReadError::Recursion(message.into()),
                _ => runtime(format!("json.loads raised {raised:?}")),
            });
        }
        Ok(None)
    }
}

/// The `json.loads` table of a recorded call of `read_file_log_file`.
fn table_of(call: &Call) -> Result<Table, Error> {
    let expected = call
        .result()
        .ok_or_else(|| Error::Value("no result".into()))?;
    let rows = expected
        .get("loads")?
        .as_list()?
        .iter()
        .map(|row| {
            let row = row.as_list()?;
            Ok((row[0].as_str()?.to_owned(), row[1].clone()))
        })
        .collect::<Result<Vec<_>, Error>>()?;
    Ok(Table {
        rows,
        asked: Vec::new(),
    })
}

/// The result `read_file_log_file` of the recorder returns: entries or error, and the
/// lines `json.loads` was asked for.
fn read_value(outcome: Result<Vec<Json>, ReadError>, table: &mut Table) -> Value {
    let loads = Value::List(std::mem::take(&mut table.asked));
    match outcome {
        Ok(entries) => Value::map([
            (
                "entries",
                Value::List(entries.iter().map(Json::value).collect()),
            ),
            ("loads", loads),
        ]),
        Err(e) => Value::map([
            (
                "error",
                Value::list([Value::from(e.class_name()), Value::from(e.to_string())]),
            ),
            ("loads", loads),
        ]),
    }
}

#[test]
fn read_file_log_file() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/read_file_log_file")?.calls {
        let mut table = table_of(call)?;
        let tree = build(&Value::List(Vec::new()))?;
        let io = |e: std::io::Error| Error::Value(e.to_string());
        let content = call.arg("content")?;
        let content = if content.is_null() {
            Vec::new()
        } else {
            content.as_bytes()?.to_vec()
        };
        let mut path = PyPath::new("log.json");
        match call.arg("layout")?.as_str()? {
            "dir" => fs::create_dir(tree.root.join("log.json")).map_err(io)?,
            "file" => fs::write(tree.root.join("log.json"), &content).map_err(io)?,
            "unreadable" => {
                fs::write(tree.root.join("log.json"), &content).map_err(io)?;
                fs::set_permissions(
                    tree.root.join("log.json"),
                    fs::Permissions::from_mode(0o000),
                )
                .map_err(io)?;
            }
            "locked" => {
                fs::create_dir(tree.root.join("d")).map_err(io)?;
                fs::write(tree.root.join("d/log.json"), &content).map_err(io)?;
                fs::set_permissions(tree.root.join("d"), fs::Permissions::from_mode(0o000))
                    .map_err(io)?;
                path = PyPath::new("d/log.json");
            }
            "long" | "long missing" => path = PyPath::new(long_path()),
            _ => {}
        }
        let level = optional_str(call.arg("level")?)?;
        let contains = optional_str(call.arg("contains")?)?;
        let timezone = optional_str(call.arg("timezone")?)?;
        let from_time = optional_str(call.arg("from_time")?)?;
        let to_time = optional_str(call.arg("to_time")?)?;
        let options = ReadOptions {
            limit: call.arg("limit")?.as_i64()?,
            level: level.as_deref(),
            contains: contains.as_deref(),
            from_time: from_time.as_deref(),
            to_time: to_time.as_deref(),
            tail: call.arg("tail")?.as_bool()?,
            timezone: timezone.as_deref(),
        };
        let fs = Fs::new(&tree.root);
        let outcome = in_folder(&tree.root, || {
            if call.arg("layout")?.as_str()? == "long" {
                // The folders of the recorder's `_LONG`, one relative path at a time.
                for depth in 1..=2040 {
                    std::fs::create_dir(format!("{}x", "x/".repeat(depth - 1))).map_err(io)?;
                }
                std::fs::write(long_path(), &content).map_err(io)?;
            }
            Ok::<_, Error>(logread::read_file_log(&fs, &path, &options, &mut table))
        })??;
        if call.label.contains(": refused ") {
            // Python runs the call (the case holds its outcome); the port refuses it:
            // `contains` on a str with a lone surrogate.
            let class = outcome.as_ref().err().map(PyException::class_name);
            assert_eq!(class, Some("NotImplementedError"), "{:?}", call.label);
            call.skip("a call the port refuses with NotImplementedError");
            continue;
        }
        report.add(call.compare_result(read_value(outcome, &mut table)));
    }
    report.finish();
    Ok(())
}

#[test]
fn read_file_log_wide_limit() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/read_file_log_wide_limit")?.calls {
        let mut table = table_of(call)?;
        let tree = build(&Value::List(Vec::new()))?;
        fs::write(tree.root.join("log.json"), call.arg("content")?.as_bytes()?)
            .map_err(|e| Error::Value(e.to_string()))?;
        // `str(limit)` of a Python int: an optional `-` and decimal digits.
        let text = call.arg("limit")?.as_str()?;
        let (negative, digits) = match text.strip_prefix('-') {
            Some(digits) => (true, digits),
            None => (false, text),
        };
        let limit = BigInt::from_ascii_digits(digits.as_bytes(), negative);
        let options = ReadOptions {
            limit: logread::saturating_limit(&limit),
            tail: call.arg("tail")?.as_bool()?,
            ..ReadOptions::default()
        };
        let fs = Fs::new(&tree.root);
        let outcome = in_folder(&tree.root, || {
            logread::read_file_log(&fs, &PyPath::new("log.json"), &options, &mut table)
        })?;
        report.add(call.compare_result(read_value(outcome, &mut table)));
    }
    report.finish();
    Ok(())
}

#[test]
fn read_file_log_border() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/read_file_log_border")?.calls {
        let mut table = table_of(call)?;
        let tree = build(&Value::List(Vec::new()))?;
        let border = usize::try_from(call.arg("border")?.as_i64()?)
            .map_err(|e| Error::Value(e.to_string()))?;
        let head = call.arg("head")?.as_bytes()?;
        // Blank lines, then `"` and the head up to the byte `border`, then the tail.
        let mut content = vec![b'\n'; border - 1 - head.len()];
        content.push(b'"');
        content.extend_from_slice(head);
        content.extend_from_slice(call.arg("tail")?.as_bytes()?);
        fs::write(tree.root.join("log.json"), &content).map_err(|e| Error::Value(e.to_string()))?;
        let fs = Fs::new(&tree.root);
        let outcome = in_folder(&tree.root, || {
            logread::read_file_log(
                &fs,
                &PyPath::new("log.json"),
                &ReadOptions::default(),
                &mut table,
            )
        })?;
        report.add(call.compare_result(read_value(outcome, &mut table)));
    }
    report.finish();
    Ok(())
}

// ------------------------------------------------------------------------- track config

/// The recorder's `_LoguruRecorder` and `_StdLoggingRecorder`.
struct Recorder {
    calls: Vec<Value>,
    next_id: i64,
    failing: Vec<i64>,
}

impl Recorder {
    fn message(&mut self, kind: &str, text: &str, keywords: &[&str]) {
        self.calls.push(Value::list([
            Value::from(kind),
            Value::from(text),
            Value::list(keywords.iter().map(|k| Value::from(*k))),
        ]));
    }

    fn add(&mut self, target: &str, options: Vec<(&str, &str)>) -> i64 {
        let id = self.next_id;
        self.calls.push(Value::list([
            Value::from("add"),
            Value::from(target),
            Value::map(options),
            Value::Int(id),
        ]));
        self.next_id += 1;
        id
    }

    fn set(&mut self, logger: &str, attribute: &str, value: Value) {
        self.calls.push(Value::list([
            Value::from("set"),
            Value::from(logger),
            Value::from(attribute),
            value,
        ]));
    }
}

impl LoguruControl for Recorder {
    fn remove(&mut self, id: i64) -> PyResult<()> {
        self.calls
            .push(Value::list([Value::from("remove"), Value::Int(id)]));
        if self.failing.contains(&id) {
            return Err(PyError::value(format!(
                "There is no existing handler with id {id}"
            )));
        }
        Ok(())
    }

    fn debug_remove_failed(&mut self, message: &str, _error: &PyError) {
        self.message("debug", message, &["exc_info"]);
    }

    fn error(&mut self, message: &str) {
        self.message("error", message, &[]);
    }

    fn info(&mut self, message: &str) {
        self.message("info", message, &[]);
    }

    fn add_console(&mut self, level: &str) -> i64 {
        self.add(
            "stderr",
            vec![
                ("backtrace", "True"),
                ("diagnose", "False"),
                ("enqueue", "True"),
                ("level", level),
            ],
        )
    }

    fn add_file(&mut self, path: &PyPath, level: &str) -> i64 {
        self.add(
            &path.text(),
            vec![
                ("backtrace", "True"),
                ("diagnose", "False"),
                ("enqueue", "True"),
                ("level", level),
                ("retention", FILE_RETENTION),
                ("rotation", FILE_ROTATION),
                ("serialize", "True"),
            ],
        )
    }

    fn redirect_standard_logging(&mut self) {
        let handlers = || Value::list([Value::from("InterceptHandler")]);
        self.calls.push(Value::list([
            Value::from("basicConfig"),
            Value::map([("handlers", handlers()), ("level", Value::Int(0))]),
        ]));
        self.set("uvicorn.access", "handlers", handlers());
        for name in REDIRECTED_LOGGERS {
            self.set(name, "handlers", handlers());
            self.set(name, "propagate", Value::Bool(false));
        }
    }
}

#[test]
fn logging_track_config_state() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/logging_track_config_state")?.calls {
        let logging = TrackedLogging {
            console_level: optional_str(call.arg("console_level")?)?,
            file_level: optional_str(call.arg("file_level")?)?,
            file_path: optional_str(call.arg("file_path")?)?.map(PyPath::new),
        };
        let mut handlers = HandlerIds {
            console: optional_i64(call.arg("console_handler_id")?)?,
            file: optional_i64(call.arg("file_handler_id")?)?,
        };
        let mut recorder = Recorder {
            calls: Vec::new(),
            next_id: call.arg("next_id")?.as_i64()?,
            failing: call
                .arg("failing")?
                .as_list()?
                .iter()
                .map(Value::as_i64)
                .collect::<Result<_, _>>()?,
        };
        let env_level = optional_str(call.arg("env_level")?)?;
        let error = match eoslog::track_config_plan(
            call.arg("path")?.as_str()?,
            &logging,
            env_level.as_deref(),
            handlers,
        ) {
            Ok(actions) => {
                eoslog::apply_track_config(&actions, &mut handlers, &mut recorder);
                Value::Null
            }
            Err(e) => error_value(&e),
        };
        let id = |id: Option<i64>| id.map_or(Value::Null, Value::Int);
        report.add(call.compare_result(Value::map([
            ("calls", Value::List(recorder.calls)),
            ("error", error),
            (
                "console_level",
                text_or_null(logging.console_level.as_deref()),
            ),
            ("file_level", text_or_null(logging.file_level.as_deref())),
            ("console_handler_id", id(handlers.console)),
            ("file_handler_id", id(handlers.file)),
        ])));
    }
    report.finish();
    Ok(())
}

// ------------------------------------------------------------------------- InterceptHandler

/// The file of the module `logging` (`logging.__file__`), as far as the depth compares it.
const LOGGING_FILE: &str = "/usr/lib/python3.13/logging/__init__.py";
/// The file of `InterceptHandler.emit`.
const EMIT_FILE: &str = "src/akkudoktoreos/core/logging.py";

#[test]
fn intercept_emit() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/intercept_emit")?.calls {
        let expected = call
            .result()
            .ok_or_else(|| Error::Value("no result".into()))?;
        if expected.as_map()?.contains_key("skipped") {
            call.skip("the recorder did not call emit (the standard logger drops the record)");
            continue;
        }
        let record = StdRecord {
            name: call.arg("name")?.as_str()?.to_owned(),
            levelno: call.arg("levelno")?.as_i64()?,
            levelname: call.arg("levelname")?.as_str()?.to_owned(),
            message: call.arg("message")?.as_str()?.to_owned(),
            exception: call.arg("with_exception")?.as_bool()?,
        };
        // `logging.currentframe()` is the frame of `emit`; through a standard logger the
        // frames of `logging` follow it.
        let frames: Vec<&str> = if call.arg("via_logger")?.as_bool()? {
            vec![EMIT_FILE, LOGGING_FILE, LOGGING_FILE, LOGGING_FILE]
        } else {
            vec![EMIT_FILE]
        };
        let actual = match eoslog::intercept_emit(&record, &frames, LOGGING_FILE) {
            Ok(None) => Value::map([("calls", Value::List(Vec::new())), ("error", Value::Null)]),
            Ok(Some(forward)) => Value::map([
                (
                    "calls",
                    Value::list([
                        Value::list([
                            Value::from("bind"),
                            Value::map([(
                                eoslog::INTERCEPT_EXTRA.0,
                                Value::from(eoslog::INTERCEPT_EXTRA.1),
                            )]),
                        ]),
                        Value::list([
                            Value::from("opt"),
                            Value::Int(forward.depth),
                            Value::Bool(forward.exception),
                        ]),
                        Value::list([
                            Value::from("log"),
                            Value::from(forward.level.as_str()),
                            Value::from(forward.message.as_str()),
                        ]),
                    ]),
                ),
                ("error", Value::Null),
            ]),
            Err(e) => Value::map([
                ("calls", Value::List(Vec::new())),
                ("error", error_value(&e)),
            ]),
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn effective_console_level() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/effective_console_level")?.calls {
        let (level, error) = eoslog::effective_console_level(
            optional_str(call.arg("console_level")?)?.as_deref(),
            optional_str(call.arg("env_level")?)?.as_deref(),
        );
        report.add(call.compare_result(Value::map([
            ("level", Value::from(level)),
            ("error", text_or_null(error.as_deref())),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn logging_levels() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("core/logging/logging_levels")?.calls {
        report.add(call.compare_result(Value::list(LOGGING_LEVELS.map(Value::from))));
    }
    report.finish();
    Ok(())
}
