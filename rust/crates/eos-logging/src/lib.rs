//! Live sinks for `core/logging.py` and the log reader of `server/eos.py`.
//!
//! Share one [`Logger`] with the HTTP application and the configuration owner.
//! Call [`Logger::update`] at startup and on explicit logging assignments, and
//! [`Logger::refresh`] when rebuilding configuration. Writes are synchronous, so a
//! subsequent log request can see them without waiting for a background task.

mod endpoint;
mod files;
mod record;

use std::io::{self, IsTerminal, Write};
use std::os::unix::ffi::OsStrExt;
use std::path::Path;
use std::sync::Mutex;
use std::time::Instant;

use eos_commonsettings::logsettings;
use eos_config::config::ConfigEos;
use eos_core::logging::{HandlerIds, TrackAction, TrackedLogging, track_config_plan};
use eos_core::loguru::{self, LevelArg, Record};
use eos_core::pathlib::PyPath;
use eos_http::log::{Level, LogRecord, LogSink};
use eos_pydantic::ext::PathObject;
use eos_pydantic::value::Value;

pub use endpoint::handle;

/// Setup failures omit configuration values, paths and OS messages.
#[derive(Debug, PartialEq, Eq)]
pub enum Error {
    /// Invalid logging configuration, including a rejected environment fallback.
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
    let mut tracked = TrackedLogging {
        console_level: level("logging/console_level")?,
        file_level: level("logging/file_level")?,
        file_path: file_path(config),
    };
    let mut env = Value::None;
    if (tracked.console_level.is_none() || tracked.file_level.is_none())
        && let Some(text) = fallback
    {
        env = logsettings::validate_level(&Value::from(text)).map_err(|_| Error::Settings)?;
    }
    let actions = track_config_plan(
        "logging",
        &mut tracked,
        env.as_str_like(),
        HandlerIds::default(),
    )
    .map_err(|_| Error::Settings)?;
    Ok((tracked, actions))
}

struct Outputs {
    settings: Option<TrackedLogging>,
    console: Box<dyn Write + Send>,
    color: bool,
    console_level: i64,
    file: Option<(PyPath, i64)>,
}

impl Outputs {
    fn write(&mut self, record: &Record) -> Result<(), Error> {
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
            outputs: Mutex::new(Outputs {
                settings: None,
                console,
                color,
                console_level: 20,
                file: None,
            }),
        }
    }

    /// Apply `logging_track_config` to the live model. Assignments of the default
    /// levels affect the current model only. Unchanged settings reuse the sinks.
    ///
    /// # Errors
    ///
    /// Returns a safe setup error. A failed file switch leaves file logging disabled.
    pub fn update(&self, config: &mut ConfigEos) -> Result<(), Error> {
        let (settings, actions) = settings(config, self.fallback.as_deref())?;
        for (field, value) in [
            ("console_level", &settings.console_level),
            ("file_level", &settings.file_level),
        ] {
            if let Some(value) = value
                && matches!(
                    config.get_nested_value(&format!("logging/{field}")),
                    Ok(Value::None)
                )
            {
                config
                    .assign("logging", field, Value::from(value.as_str()))
                    .map_err(|_| Error::Settings)?;
            }
        }
        self.configure(settings, actions)
    }

    /// Refresh sinks after a merge, reset, reload or output directory change.
    /// These operations leave unset levels null in the configuration returned
    /// by REST, since Python's nested logging callback did not run.
    ///
    /// # Errors
    ///
    /// As for [`Logger::update`].
    pub fn refresh(&self, config: &ConfigEos) -> Result<(), Error> {
        let (settings, actions) = settings(config, self.fallback.as_deref())?;
        self.configure(settings, actions)
    }

    fn configure(&self, settings: TrackedLogging, actions: Vec<TrackAction>) -> Result<(), Error> {
        let mut output = self.outputs.lock().map_err(|_| Error::Write)?;
        if output.settings.as_ref() == Some(&settings) {
            return Ok(());
        }
        output.settings = None;
        output.file = None;
        let level_no =
            |name: &str| loguru::sink_levelno(LevelArg::Name(name)).map_err(|_| Error::Settings);
        for action in actions {
            match action {
                TrackAction::AddConsole { level } => output.console_level = level_no(&level)?,
                TrackAction::AddFile { path, level } => {
                    files::open(Path::new(path.as_os_str()), true).map_err(|_| Error::File)?;
                    output.file = Some((path, level_no(&level)?));
                }
                TrackAction::Info(message) => {
                    output.write(&record::build(self.started, "INFO", "logging", &message)?)?;
                }
                // The fallback warning occurs after removal, before either sink is
                // added. HTTP redirection is permanent through the LogSink impl.
                TrackAction::Error(_)
                | TrackAction::RemoveFile(_)
                | TrackAction::RemoveConsole(_)
                | TrackAction::RedirectStandardLogging => {}
            }
        }
        output.settings = Some(settings);
        Ok(())
    }

    #[track_caller]
    fn emit(&self, level: &'static str, source: &'static str, message: &str) {
        let result = record::build(self.started, level, source, message).and_then(|record| {
            self.outputs
                .lock()
                .map_err(|_| Error::Write)?
                .write(&record)
        });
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
}

impl LogSink for Logger {
    fn log(&self, record: LogRecord) {
        let (source, message) = record::http_summary(&record);
        self.emit(record::level_name(record.level), source, &message);
    }

    fn provider_failure(&self, id: &'static str, enabled: bool) {
        // The integration recognizes this phrase. Never include the request or error text.
        let level = if enabled { "ERROR" } else { "WARNING" };
        self.emit(
            level,
            "prediction",
            &format!("Provider {id} fails on update"),
        );
    }

    fn exception(&self, class: &str, _message: &str) {
        self.emit("ERROR", "loguru", record::exception_summary(class));
    }
}

#[cfg(test)]
mod tests;
