//! The log lines of the HTTP layer, as a seam.
//!
//! The reference logs through loguru (`logger.exception(cause)` of `error.py`, the
//! warnings and errors of the retention manager) and through the standard `logging`
//! module (uvicorn's `uvicorn.error` logger: `Invalid HTTP request received.`,
//! `Exception in ASGI application`), which EOS routes into loguru
//! (`core/logging.py`, `InterceptHandler`). The REST cases do not compare log lines
//! (`rust/PORTING.md`, "The HTTP layer"): the layer hands each line as a [`LogRecord`] to
//! a [`LogSink`], and the application crate writes them with the logging port of
//! `eos-core`.

use std::sync::Mutex;

/// The level of a line (loguru's names).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Level {
    /// `DEBUG`.
    Debug,
    /// `INFO`.
    Info,
    /// `WARNING`.
    Warning,
    /// `ERROR`.
    Error,
}

/// One log line.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRecord {
    /// The logger: `loguru` for EOS's own lines, `uvicorn.error` for uvicorn's,
    /// `uvicorn.access` for its access lines, `asyncio` for those of the event loop.
    pub logger: &'static str,
    /// The level.
    pub level: Level,
    /// The message.
    pub message: String,
    /// The exception the line carries (`logger.exception`, `exc_info`): class and
    /// `str()`. The traceback of the reference is not reproduced.
    pub exception: Option<(String, String)>,
}

impl LogRecord {
    /// `logger.exception(exc)` of loguru: level `ERROR`, message `str(exc)`, with the
    /// exception.
    pub fn exception(class: &str, message: &str) -> Self {
        Self {
            logger: "loguru",
            level: Level::Error,
            message: message.to_owned(),
            exception: Some((class.to_owned(), message.to_owned())),
        }
    }

    /// `logger.exception(cause)` while the exception `class` with `str()` `text` is
    /// handled: the message is `str(cause)`, the exception is the handled one (loguru
    /// reads `sys.exc_info()`).
    pub fn exception_while(message: &str, class: &str, text: &str) -> Self {
        Self {
            logger: "loguru",
            level: Level::Error,
            message: message.to_owned(),
            exception: Some((class.to_owned(), text.to_owned())),
        }
    }

    /// `logger.<level>(message)` of loguru.
    pub fn loguru(level: Level, message: &str) -> Self {
        Self {
            logger: "loguru",
            level,
            message: message.to_owned(),
            exception: None,
        }
    }

    /// `self.logger.error(message, exc_info=exc)` of uvicorn.
    pub fn uvicorn_error(message: &str, class: &str, text: &str) -> Self {
        Self {
            logger: "uvicorn.error",
            level: Level::Error,
            message: message.to_owned(),
            exception: Some((class.to_owned(), text.to_owned())),
        }
    }

    /// `self.access_logger.info(...)` of uvicorn: an access line.
    pub fn uvicorn_access(message: &str) -> Self {
        Self {
            logger: "uvicorn.access",
            level: Level::Info,
            message: message.to_owned(),
            exception: None,
        }
    }

    /// `self.logger.<level>(message)` of uvicorn.
    pub fn uvicorn(level: Level, message: &str) -> Self {
        Self {
            logger: "uvicorn.error",
            level,
            message: message.to_owned(),
            exception: None,
        }
    }

    /// `logger.error(message, exc_info=exc)` of asyncio's `default_exception_handler`
    /// (logger `asyncio`).
    pub fn asyncio_error(message: &str, class: &str, text: &str) -> Self {
        Self {
            logger: "asyncio",
            level: Level::Error,
            message: message.to_owned(),
            exception: Some((class.to_owned(), text.to_owned())),
        }
    }

    /// `self.logger.warning(message)` of uvicorn.
    pub fn uvicorn_warning(message: &str) -> Self {
        Self {
            logger: "uvicorn.error",
            level: Level::Warning,
            message: message.to_owned(),
            exception: None,
        }
    }
}

/// Where the lines go.
pub trait LogSink: Send + Sync {
    /// Write one line.
    fn log(&self, record: LogRecord);

    /// Report a failure using only the static identifier from the provider registry.
    fn provider_failure(&self, id: &'static str, enabled: bool) {
        let level = if enabled {
            Level::Error
        } else {
            Level::Warning
        };
        self.log(LogRecord::loguru(
            level,
            &format!("Provider {id} fails on update"),
        ));
    }

    /// Log an exception whose message and exception text are identical.
    /// A sink that writes immediately can borrow even a large validation log.
    fn exception(&self, class: &str, message: &str) {
        self.log(LogRecord::exception(class, message));
    }
}

/// Writes every line to the standard error stream.
#[derive(Debug, Default)]
pub struct StderrLog;

impl LogSink for StderrLog {
    fn exception(&self, class: &str, message: &str) {
        eprintln!("ERROR loguru: {message} [{class}: {message}]");
    }

    fn log(&self, record: LogRecord) {
        let level = match record.level {
            Level::Debug => "DEBUG",
            Level::Info => "INFO",
            Level::Warning => "WARNING",
            Level::Error => "ERROR",
        };
        match &record.exception {
            Some((class, text)) => {
                eprintln!(
                    "{level} {}: {} [{class}: {text}]",
                    record.logger, record.message
                );
            }
            None => eprintln!("{level} {}: {}", record.logger, record.message),
        }
    }
}

/// Keeps every line, for tests.
#[derive(Debug, Default)]
pub struct MemoryLog {
    records: Mutex<Vec<LogRecord>>,
}

impl MemoryLog {
    /// The lines so far, and forget them.
    pub fn take(&self) -> Vec<LogRecord> {
        self.records
            .lock()
            .map(|mut records| std::mem::take(&mut *records))
            .unwrap_or_default()
    }
}

impl LogSink for MemoryLog {
    fn log(&self, record: LogRecord) {
        if let Ok(mut records) = self.records.lock() {
            records.push(record);
        }
    }
}
