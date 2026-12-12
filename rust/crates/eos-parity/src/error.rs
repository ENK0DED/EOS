//! Errors of loading a golden case and of reading its values.

use std::fmt;
use std::path::PathBuf;

/// A golden case that cannot be loaded, or a value that is not what the test asked for.
#[derive(Debug)]
pub enum Error {
    /// The case file cannot be read.
    Io {
        /// The file.
        path: PathBuf,
        /// The cause.
        source: std::io::Error,
    },
    /// The case file is not a golden case of the supported format.
    Format {
        /// The file.
        path: PathBuf,
        /// Where in the file and what is wrong.
        message: String,
    },
    /// A value has another type than the test asked for, or is missing.
    Value(String),
}

impl Error {
    /// Returns a [`Error::Value`] for a value of the wrong kind.
    pub(crate) fn kind(expected: &str, found: &str) -> Self {
        Self::Value(format!("expected {expected}, found {found}"))
    }
}

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io { path, source } => {
                write!(f, "golden case {} cannot be read: {source}", path.display())
            }
            Self::Format { path, message } => {
                write!(f, "golden case {} is malformed: {message}", path.display())
            }
            Self::Value(message) => f.write_str(message),
        }
    }
}

impl std::error::Error for Error {
    fn source(&self) -> Option<&(dyn std::error::Error + 'static)> {
        match self {
            Self::Io { source, .. } => Some(source),
            _ => None,
        }
    }
}
