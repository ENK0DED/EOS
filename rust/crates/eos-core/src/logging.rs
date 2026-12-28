//! `akkudoktoreos/core/logging.py` (without `read_file_log`, see [`crate::logread`]) and
//! `akkudoktoreos/core/logabc.py`.
//!
//! - [`LOGGING_LEVELS`] of `logabc.py`.
//! - `logging_track_config` as a description of what it does: [`track_config_plan`]
//!   returns the actions in their order, [`apply_track_config`] performs them on a
//!   [`LoguruControl`] the way the function does (a failing removal is logged at DEBUG).
//! - `InterceptHandler.emit` as a function on the data of a standard logging record:
//!   [`intercept_emit`].
//!
//! The settings model `LoggingCommonSettings` (`core/logsettings.py`) needs eos-pydantic
//! and is not ported: `logging_track_config` gets the three attributes of
//! `config_eos.logging` it reads ([`TrackedLogging`]), without the validation and the
//! callbacks of the model.

use eos_time::error::{PyError, PyResult};
use eos_time::pystr;

use crate::loguru;
use crate::pathlib::PyPath;

/// `LOGGING_LEVELS` of `core/logabc.py`.
pub const LOGGING_LEVELS: [&str; 6] = ["TRACE", "DEBUG", "INFO", "WARNING", "ERROR", "CRITICAL"];

/// The `rotation` of the file handler.
pub const FILE_ROTATION: &str = "100 MB";
/// The `retention` of the file handler.
pub const FILE_RETENTION: &str = "3 days";
/// The standard loggers whose handlers become an `InterceptHandler` and which no longer
/// propagate (besides `uvicorn.access`, which keeps propagating).
pub const REDIRECTED_LOGGERS: [&str; 3] = ["uvicorn", "uvicorn.error", "fastapi"];
/// The template of the DEBUG message of a failing `logger.remove`.
pub const REMOVE_FAILED_TEMPLATE: &str = "Exception on logger.remove: {}";

/// `QUIET_ACCESS_PATHS`: the access log requests of the periodic polling (health check,
/// dashboard footer).
pub const QUIET_ACCESS_PATHS: [&str; 2] = ["GET /v1/health ", "GET /eosdash/footer "];

/// The attributes of `config_eos.logging` that `logging_track_config` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct TrackedLogging {
    /// `console_level`.
    pub console_level: Option<String>,
    /// `file_level`.
    pub file_level: Option<String>,
    /// `file_path` (a `Path`, always true).
    pub file_path: Option<PyPath>,
}

/// The module globals `console_handler_id` and `file_handler_id`.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HandlerIds {
    /// `console_handler_id`.
    pub console: Option<i64>,
    /// `file_handler_id`.
    pub file: Option<i64>,
}

/// One thing `logging_track_config` asks loguru or the standard logging to do.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum TrackAction {
    /// `logger.remove(id)` of the console handler; on an exception
    /// `logger.debug(REMOVE_FAILED_TEMPLATE, e, exc_info=True)`. The global becomes
    /// `None` either way.
    RemoveConsole(i64),
    /// As [`TrackAction::RemoveConsole`] for the file handler.
    RemoveFile(i64),
    /// `logger.error(message)`.
    Error(String),
    /// `logger.add(sys.stderr, enqueue=True, backtrace=True, diagnose=False,
    /// level=level)`; its id becomes `console_handler_id`.
    AddConsole {
        /// `level`.
        level: String,
    },
    /// `logger.add(sink=path, rotation=FILE_ROTATION, retention=FILE_RETENTION,
    /// enqueue=True, backtrace=True, diagnose=False, level=level, serialize=True)`; its id
    /// becomes `file_handler_id`.
    AddFile {
        /// `sink`.
        path: PyPath,
        /// `level`.
        level: String,
    },
    /// `logging.basicConfig(handlers=[InterceptHandler()], level=0)`, the handlers of
    /// `uvicorn.access` and of [`REDIRECTED_LOGGERS`] set to `[InterceptHandler()]` and
    /// `propagate = False` for the latter.
    RedirectStandardLogging,
    /// `logger.info(message)`.
    Info(String),
}

/// `value or None` of an optional str.
fn given(value: Option<&str>) -> Option<&str> {
    value.filter(|text| !text.is_empty())
}

/// `_environment_level()` of the value of `EOS_LOGGING__LEVEL`: in upper case, `None` for
/// no value, an empty one or `NONE`.
pub fn environment_level(value: Option<&str>) -> Option<String> {
    given(value)
        .map(pystr::upper)
        .filter(|level| level != "NONE")
}

/// `_known_level(level, name)`: the level, or `INFO` with the message of the error for a
/// level outside [`LOGGING_LEVELS`] (case matters, `SUCCESS` is outside).
fn known_level(level: &str, name: &str) -> (String, Option<String>) {
    if LOGGING_LEVELS.contains(&level) {
        return (level.to_owned(), None);
    }
    (
        "INFO".to_owned(),
        Some(format!(
            "Invalid {name} log level '{level}' - forced to INFO."
        )),
    )
}

/// `effective_console_level(config_eos)`: the configured level, else the one of the
/// environment, else `INFO`; and the message `logger.error` gets for an unknown one.
pub fn effective_console_level(
    console_level: Option<&str>,
    env_level: Option<&str>,
) -> (String, Option<String>) {
    let level = given(console_level).map(str::to_owned);
    let level = level.or_else(|| environment_level(env_level));
    known_level(level.as_deref().unwrap_or("INFO"), "console")
}

/// `logging_track_config(config_eos, path, old_value, value)` up to the calls of loguru:
/// the actions in their order.
///
/// Rules of the reference kept here: a path is tracked when it starts with `logging`
/// (also `loggingfoo`); an empty or missing level takes the one of `env_level`, the raw
/// value of `EOS_LOGGING__LEVEL`, which is not written back to the settings; a handler id
/// of 0 counts as no handler (`if console_handler_id:`) and is not removed; an unknown
/// level is forced to `INFO` with an error; the file handler is added only with a file
/// level and a file path. The last message shows an unknown file level as it is where no
/// file path is set.
///
/// # Errors
///
/// `ValueError: Logging shall not track '<path>'` for another path.
pub fn track_config_plan(
    path: &str,
    logging: &TrackedLogging,
    env_level: Option<&str>,
    handlers: HandlerIds,
) -> PyResult<Vec<TrackAction>> {
    if !path.starts_with("logging") {
        return Err(PyError::value(format!("Logging shall not track '{path}'")));
    }
    let mut file_level = given(logging.file_level.as_deref())
        .map(str::to_owned)
        .or_else(|| environment_level(env_level));
    let mut actions = Vec::new();
    if let Some(id) = handlers.console.filter(|&id| id != 0) {
        actions.push(TrackAction::RemoveConsole(id));
    }
    if let Some(id) = handlers.file.filter(|&id| id != 0) {
        actions.push(TrackAction::RemoveFile(id));
    }
    let (console_level, error) =
        effective_console_level(logging.console_level.as_deref(), env_level);
    actions.extend(error.map(TrackAction::Error));
    actions.push(TrackAction::AddConsole {
        level: console_level.clone(),
    });
    if let (Some(level), Some(file_path)) = (&mut file_level, &logging.file_path) {
        let (known, error) = known_level(level, "file");
        actions.extend(error.map(TrackAction::Error));
        level.clone_from(&known);
        actions.push(TrackAction::AddFile {
            path: file_path.clone(),
            level: known,
        });
    }
    actions.push(TrackAction::RedirectStandardLogging);
    actions.push(TrackAction::Info(format!(
        "Logger reconfigured - console: {console_level}, file: {}.",
        file_level.as_deref().unwrap_or("None")
    )));
    Ok(actions)
}

/// What [`apply_track_config`] needs of loguru and the standard logging.
pub trait LoguruControl {
    /// `logger.remove(id)`.
    ///
    /// # Errors
    ///
    /// The exception of loguru (`ValueError` for an unknown id).
    fn remove(&mut self, id: i64) -> PyResult<()>;
    /// `logger.debug(REMOVE_FAILED_TEMPLATE, error, exc_info=True)`, with the template
    /// formatted (`message`).
    fn debug_remove_failed(&mut self, message: &str, error: &PyError);
    /// `logger.error(message)`.
    fn error(&mut self, message: &str);
    /// `logger.info(message)`.
    fn info(&mut self, message: &str);
    /// [`TrackAction::AddConsole`]; returns the handler id.
    fn add_console(&mut self, level: &str) -> i64;
    /// [`TrackAction::AddFile`]; returns the handler id.
    fn add_file(&mut self, path: &PyPath, level: &str) -> i64;
    /// [`TrackAction::RedirectStandardLogging`].
    fn redirect_standard_logging(&mut self);
}

/// Perform the actions of [`track_config_plan`] as `logging_track_config` does and
/// update the handler ids (the module globals).
pub fn apply_track_config(
    actions: &[TrackAction],
    handlers: &mut HandlerIds,
    loguru: &mut dyn LoguruControl,
) {
    for action in actions {
        match action {
            TrackAction::RemoveConsole(id) | TrackAction::RemoveFile(id) => {
                if let Err(error) = loguru.remove(*id) {
                    let message = REMOVE_FAILED_TEMPLATE.replace("{}", &error.message);
                    loguru.debug_remove_failed(&message, &error);
                }
                if matches!(action, TrackAction::RemoveConsole(_)) {
                    handlers.console = None;
                } else {
                    handlers.file = None;
                }
            }
            TrackAction::Error(message) => loguru.error(message),
            TrackAction::AddConsole { level } => handlers.console = Some(loguru.add_console(level)),
            TrackAction::AddFile { path, level } => {
                handlers.file = Some(loguru.add_file(path, level));
            }
            TrackAction::RedirectStandardLogging => loguru.redirect_standard_logging(),
            TrackAction::Info(message) => loguru.info(message),
        }
    }
}

/// `InterceptHandler.loglevel_mapping`. Its fallback is never taken: loguru's
/// `logger.level(name)` raises `ValueError` for an unknown name, not the
/// `AttributeError` the handler catches.
pub const LOGLEVEL_MAPPING: [(i64, &str); 7] = [
    (50, "CRITICAL"),
    (40, "ERROR"),
    (30, "WARNING"),
    (20, "INFO"),
    (10, "DEBUG"),
    (5, "TRACE"),
    (0, "NOTSET"),
];

/// The `extra` `InterceptHandler.emit` binds (`logger.bind(request_id="app")`).
pub const INTERCEPT_EXTRA: (&str, &str) = ("request_id", "app");

/// The fields of a standard `logging.LogRecord` that `InterceptHandler.emit` reads.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct StdRecord {
    /// `name`.
    pub name: String,
    /// `levelno`.
    pub levelno: i64,
    /// `levelname`.
    pub levelname: String,
    /// `getMessage()`.
    pub message: String,
    /// Whether `exc_info` is set.
    pub exception: bool,
}

/// What `InterceptHandler.emit` passes to loguru:
/// `logger.bind(request_id="app").opt(depth=depth, exception=exc_info).log(level,
/// message)`.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Forward {
    /// `depth`.
    pub depth: i64,
    /// Whether `exception` is an `exc_info`.
    pub exception: bool,
    /// The loguru level name.
    pub level: String,
    /// The message.
    pub message: String,
}

/// The `depth` of `emit`: 2 plus the frames of the module `logging` at the start of
/// `frame_files`, the files of the frames from `logging.currentframe()` outward.
///
/// In Python 3.13 `logging.currentframe()` is `sys._getframe(1)` called in `emit`, the
/// frame of `emit` itself, whose file is `core/logging.py`: the loop never runs and the
/// depth is always 2, also for records that come through a standard logger.
pub fn intercept_depth(frame_files: &[&str], logging_file: &str) -> i64 {
    let skipped = frame_files
        .iter()
        .take_while(|file| **file == logging_file)
        .count();
    2_i64.saturating_add(i64::try_from(skipped).unwrap_or(i64::MAX))
}

/// `is_polling_access_record(record)` on the message of the record: whether an access log
/// record is a periodic polling request.
pub fn is_polling_access_record(message: &str) -> bool {
    QUIET_ACCESS_PATHS.iter().any(|path| message.contains(path))
}

/// `InterceptHandler.emit(record)`: `None` for a DEBUG (or lower) record of a logger whose
/// name starts with `urllib3` (its text holds request URLs, some with a credential) or
/// `matplotlib`, else what goes to loguru. An INFO record of `uvicorn.access` for a
/// periodic polling request goes there at DEBUG.
///
/// # Errors
///
/// `ValueError: Level '<levelname>' does not exist` for a level name loguru does not know
/// (`NOTSET`, `Level 15`, `WARN`, lower case): `emit` lets it escape.
pub fn intercept_emit(
    record: &StdRecord,
    frame_files: &[&str],
    logging_file: &str,
) -> PyResult<Option<Forward>> {
    if ["urllib3", "matplotlib"]
        .iter()
        .any(|name| record.name.starts_with(name))
        && record.levelno <= 10
    {
        return Ok(None);
    }
    let mut level = loguru::level_by_name(&record.levelname)?.name;
    if record.name == "uvicorn.access"
        && record.levelno == 20
        && is_polling_access_record(&record.message)
    {
        "DEBUG".clone_into(&mut level);
    }
    Ok(Some(Forward {
        depth: intercept_depth(frame_files, logging_file),
        exception: record.exception,
        level,
        message: record.message.clone(),
    }))
}
