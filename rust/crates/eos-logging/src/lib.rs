//! Live sinks for `core/logging.py` and the log reader of `server/eos.py`.
//!
//! Share one [`Logger`] with the HTTP application and the configuration owner.
//! Call [`Logger::update`] at startup and whenever the configuration changed. Writes are
//! synchronous, so a subsequent log request can see them without waiting for a background
//! task.
//!
//! Every message passes the filter of the module `privacy` in front of the outputs.

mod endpoint;
mod files;
mod privacy;
mod record;

use std::io::{self, IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;
use std::sync::atomic::{AtomicI64, Ordering};
use std::time::Instant;

use eos_commonsettings::logsettings;
use eos_config::config::ConfigEos;
use eos_core::logging::{
    HandlerIds, TrackAction, TrackedLogging, is_polling_access_record, track_config_plan,
};
use eos_core::loguru::{self, LevelArg, Record};
use eos_core::pathlib::PyPath;
use eos_http::log::{Level, LogRecord, LogSink};
use eos_pydantic::ext::PathObject;
use eos_pydantic::value::Value;

pub use endpoint::handle;

/// Setup failures omit configuration values, paths and OS messages.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid logging configuration.
    Settings,
    /// The configured output cannot be opened for logging.
    File,
    /// Failed to format or write a record.
    Write,
}

impl std::fmt::Display for Error {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(match self {
            Self::Settings => "Invalid EOS logging configuration",
            Self::File => "Could not open the EOS log file",
            Self::Write => "Could not write an EOS log record",
        })
    }
}
impl std::error::Error for Error {}

fn file_path(config: &ConfigEos) -> Option<PyPath> {
    let Value::Ext(value) = config.scoped(logsettings::file_path) else {
        return None;
    };
    let path = value.0.as_any().downcast_ref::<PathObject>()?;
    Some(PyPath::new(
        config.cwd().join(&path.text).as_os_str().as_bytes(),
    ))
}

fn settings(
    config: &ConfigEos,
    fallback: Option<&str>,
) -> Result<(TrackedLogging, Vec<TrackAction>), Error> {
    let level = |field| match config.get_nested_value(field) {
        Ok(Value::None) => Ok(None),
        Ok(Value::Str(text)) => Ok(Some(text)),
        _ => Err(Error::Settings),
    };
    let tracked = TrackedLogging {
        console_level: level("logging/console_level")?,
        file_level: level("logging/file_level")?,
        file_path: file_path(config),
    };
    let actions = track_config_plan("logging", &tracked, fallback, HandlerIds::default())
        .map_err(|_| Error::Settings)?;
    Ok((tracked, actions))
}

struct Outputs {
    settings: Option<TrackedLogging>,
    console: Box<dyn Write + Send>,
    color: bool,
    console_level: i64,
    file: Option<(PyPath, i64)>,
    /// What no output may show. Kept with the outputs, so none is written without it.
    known: privacy::Known,
}

impl Outputs {
    /// The one way to the console and the file, and with it to the log endpoint.
    fn write(&mut self, record: Record) -> Result<(), Error> {
        let record = &record::for_outputs(record, &self.known);
        let console = loguru::console_line(record, self.console_level, self.color)
            .map_err(|_| Error::Write)?
            .map(|line| self.console.write_all(line.as_bytes()))
            .transpose();
        if let Some((path, level)) = &self.file
            && record.level.no >= *level
        {
            let line = record::json_line(record)?;
            files::append(Path::new(path.as_os_str()), &line).map_err(|_| Error::Write)?;
        }
        console.map(|_| ()).map_err(|_| Error::Write)
    }
}

/// Process-local logging shared with `eos_http::app::App` via [`LogSink`].
pub struct Logger {
    fallback: Option<String>,
    started: Instant,
    /// The lowest level a sink takes, to be read without waiting for a write.
    lowest: AtomicI64,
    outputs: Mutex<Outputs>,
}

impl Logger {
    /// Pass the original `EOS_LOGGING__LEVEL` value, if set. Before setup, only
    /// messages at INFO and above are written to standard error.
    pub fn new(env_level: Option<String>) -> Self {
        Self::with_console(
            env_level,
            Box::new(io::stderr()),
            io::stderr().is_terminal(),
        )
    }

    fn with_console(fallback: Option<String>, console: Box<dyn Write + Send>, color: bool) -> Self {
        Self {
            fallback,
            started: Instant::now(),
            lowest: AtomicI64::new(20),
            outputs: Mutex::new(Outputs {
                settings: None,
                console,
                color,
                console_level: 20,
                file: None,
                known: privacy::Known::environment(),
            }),
        }
    }

    /// Apply `logging_track_config` to the live model. A level of the environment is used
    /// and not written to the configuration. Unchanged settings reuse the sinks.
    ///
    /// # Errors
    ///
    /// Returns a safe setup error. A failed file switch leaves file logging disabled.
    pub fn update(&self, config: &ConfigEos) -> Result<(), Error> {
        // Also when the settings of the log are invalid or the same as before: any other
        // setting can hold a new secret.
        self.outputs
            .lock()
            .map_err(|_| Error::Write)?
            .known
            .refresh(config);
        let (settings, actions) = settings(config, self.fallback.as_deref())?;
        self.configure(settings, actions)
    }

    fn configure(&self, settings: TrackedLogging, actions: Vec<TrackAction>) -> Result<(), Error> {
        let mut output = self.outputs.lock().map_err(|_| Error::Write)?;
        if output.settings.as_ref() == Some(&settings) {
            return Ok(());
        }
        let result = self.replace(&mut output, settings, actions);
        let file = output.file.as_ref().map(|(_, level)| *level);
        let lowest = file.map_or(output.console_level, |file| file.min(output.console_level));
        self.lowest.store(lowest, Ordering::Relaxed);
        result
    }

    fn replace(
        &self,
        output: &mut Outputs,
        settings: TrackedLogging,
        actions: Vec<TrackAction>,
    ) -> Result<(), Error> {
        output.settings = None;
        output.file = None;
        let level_no =
            |name: &str| loguru::sink_levelno(LevelArg::Name(name)).map_err(|_| Error::Settings);
        let mut errors = Vec::new();
        for action in actions {
            match action {
                TrackAction::AddConsole { level } => output.console_level = level_no(&level)?,
                TrackAction::AddFile { path, level } => {
                    files::open(Path::new(path.as_os_str()), true).map_err(|_| Error::File)?;
                    output.file = Some((path, level_no(&level)?));
                }
                TrackAction::Info(message) => {
                    for error in errors.drain(..) {
                        output.write(record::build(self.started, "ERROR", "logging", error)?)?;
                    }
                    output.write(record::build(self.started, "INFO", "logging", &message)?)?;
                }
                // Python logs an unknown console level again once the sinks are there
                // (`effective_console_level` in `run_eos`). The text names the level,
                // which can only come from the environment, and stays out of the log.
                TrackAction::Error(message) => errors.push(if message.contains("console") {
                    "Invalid console log level - forced to INFO."
                } else {
                    "Invalid file log level - forced to INFO."
                }),
                // HTTP redirection is permanent through the LogSink impl.
                TrackAction::RemoveFile(_)
                | TrackAction::RemoveConsole(_)
                | TrackAction::RedirectStandardLogging => {}
            }
        }
        output.settings = Some(settings);
        Ok(())
    }

    #[track_caller]
    fn emit(&self, level: &'static str, source: &'static str, message: &str) {
        self.write_record(record::build(self.started, level, source, message));
    }

    fn write_record(&self, record: Result<Record, Error>) {
        let result =
            record.and_then(|record| self.outputs.lock().map_err(|_| Error::Write)?.write(record));
        if let Err(error) = result {
            let _ = writeln!(io::stderr(), "{error}");
        }
    }

    /// Emit a fixed, trusted application message. Keep request data and error
    /// strings out of this API. Use the HTTP and EMS methods for those events.
    #[track_caller]
    pub fn event(&self, level: Level, message: &'static str) {
        self.emit(record::level_name(level), "server", message);
    }

    /// Emit a fixed trace diagnostic, below the HTTP layer's DEBUG level.
    #[track_caller]
    pub fn trace(&self, message: &'static str) {
        self.emit("TRACE", "server", message);
    }

    /// Emit a fixed critical failure, above the HTTP layer's ERROR level.
    #[track_caller]
    pub fn critical(&self, message: &'static str) {
        self.emit("CRITICAL", "server", message);
    }

    /// Record the most recent `EnergyManagement.log`. Diagnostic details can
    /// include provider replies, identifiers, configuration values and URLs.
    pub fn ems_diagnostics(&self, messages: &[String]) {
        for message in messages {
            let (level, summary) = if message.starts_with("Prediction update failed") {
                (Level::Error, "Prediction update failed")
            } else if message.starts_with("Adapter update failed") {
                (Level::Error, "Adapter update failed")
            } else if message.starts_with("Tail forecast shortened:") {
                (Level::Warning, "Tail forecast shortened")
            } else if message.starts_with("The thermal plan is valid for") {
                (
                    Level::Warning,
                    "The thermal plan can end before the next run. Set thermal.plan_ttl_seconds \
                     higher than ems.interval plus the duration of two runs.",
                )
            } else {
                (Level::Warning, "EMS planning diagnostic")
            };
            self.emit(record::level_name(level), "ems", summary);
        }
    }

    /// Report a failed EMS run with the recognized stage, discarding other text.
    pub fn ems_error(&self, phase: &str) {
        let message = match phase {
            "DATA_AQUISITION" | "FORECAST_RETRIEVAL" | "OPTIMIZATION" | "CONTROL_DISPATCH"
            | "IDLE" => format!("Energy management failed - phase {phase}"),
            _ => "Energy management failed".to_owned(),
        };
        self.emit("ERROR", "ems", &message);
    }

    /// Name the report of a failed EMS run by its id, a random UUID.
    pub fn ems_report(&self, id: eos_pydantic::uuid::Uuid) {
        let message = format!("EMS diagnostic report {}", id.hyphenated());
        self.emit("ERROR", "ems", &message);
    }
}

/// The messages of the library crates. They have the text and the module of the reference.
impl eos_log::Sink for Logger {
    fn enabled(&self, level: eos_log::Level) -> bool {
        level.no() >= self.lowest.load(Ordering::Relaxed)
    }

    fn write(&self, message: &eos_log::Record<'_>) {
        // The records of the configuration below WARNING are for developers and can hold any
        // value. The others name settings, devices and entities.
        if message.module.starts_with("config.") && message.level < eos_log::Level::Warning {
            return;
        }
        self.write_record(record::library(self.started, message));
    }
}

impl LogSink for Logger {
    fn log(&self, record: LogRecord) {
        let (source, message) = record::http_summary(&record);
        // The periodic polling is noise at INFO (`InterceptHandler.emit`).
        let level = if record.logger == "uvicorn.access"
            && matches!(record.level, Level::Info)
            && is_polling_access_record(&record.message)
        {
            Level::Debug
        } else {
            record.level
        };
        self.emit(record::level_name(level), source, &message);
    }

    // `eos-prediction` logs the failure itself, with its reason.
    fn provider_failure(&self, _id: &'static str, _enabled: bool) {}

    fn exception(&self, class: &str, _message: &str) {
        self.emit("ERROR", "loguru", record::exception_summary(class));
    }
}

#[cfg(test)]
mod tests;
