//! The records the reference writes with loguru's `logger`.
//!
//! The port does not format or write log lines: each call of `logger.<level>(message)`
//! of the reference is a [`LogRecord`] with the level and the formatted message, kept by
//! the [`Registry`](crate::coreabc::Registry) of the process (`Registry::log`,
//! `Registry::take_logs`). The golden cases record loguru's records the same way.

/// A level of loguru.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord)]
pub enum Level {
    /// `TRACE` (5).
    Trace,
    /// `DEBUG` (10).
    Debug,
    /// `INFO` (20).
    Info,
    /// `SUCCESS` (25).
    Success,
    /// `WARNING` (30).
    Warning,
    /// `ERROR` (40).
    Error,
    /// `CRITICAL` (50).
    Critical,
}

impl Level {
    /// loguru's name of the level (`record["level"].name`).
    #[must_use]
    pub fn name(self) -> &'static str {
        match self {
            Self::Trace => "TRACE",
            Self::Debug => "DEBUG",
            Self::Info => "INFO",
            Self::Success => "SUCCESS",
            Self::Warning => "WARNING",
            Self::Error => "ERROR",
            Self::Critical => "CRITICAL",
        }
    }
}

/// One call of `logger.<level>(message)`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LogRecord {
    /// The level.
    pub level: Level,
    /// The message after loguru's formatting (`record["message"]`).
    pub message: String,
}
