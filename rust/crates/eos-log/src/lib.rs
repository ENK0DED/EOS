//! `logger.<level>(message)` of the library crates.
//!
//! A crate writes `eos_log::warning!("prediction.elecpricefixed", "...")` where the
//! reference calls its `logger`: the module below `akkudoktoreos` that logs there, then the
//! arguments of `format!`. The message goes to the [`Sink`] of the thread ([`with_sink`]),
//! else to that of the process ([`install`]). Without a sink nothing happens, and the
//! arguments are formatted only if the sink takes the level. The expressions among them
//! are always evaluated, as with `format_args!`: pass a value that is costly to make as
//! something that makes it in its `Display`.
//!
//! This crate keeps no message and takes no lock. A message that a sink itself causes is
//! dropped, so a sink cannot wait for itself. A thread that a crate starts works for the
//! caller: hand its sink on with [`current`] and [`with_sink`].

mod address;

pub use address::{Address, address};

use std::cell::{Cell, RefCell};
use std::fmt::Arguments;
use std::panic::Location;
use std::sync::{Arc, Mutex, OnceLock, PoisonError};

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

    /// loguru's number of the level (`record["level"].no`).
    #[must_use]
    pub fn no(self) -> i64 {
        match self {
            Self::Trace => 5,
            Self::Debug => 10,
            Self::Info => 20,
            Self::Success => 25,
            Self::Warning => 30,
            Self::Error => 40,
            Self::Critical => 50,
        }
    }
}

/// One message on its way to a [`Sink`].
#[derive(Clone, Copy, Debug)]
pub struct Record<'a> {
    /// The level.
    pub level: Level,
    /// The Python module that logs it, below `akkudoktoreos` (`prediction.elecpricefixed`).
    pub module: &'static str,
    /// The formatted message (`record["message"]`).
    pub message: &'a str,
    /// The Rust source that logs it.
    pub location: &'static Location<'static>,
}

/// Where the messages go.
pub trait Sink: Send + Sync {
    /// Whether a message of this level is written anywhere. Asked before the message is
    /// formatted, so it has to be cheap.
    fn enabled(&self, level: Level) -> bool;

    /// Write one message. The callers may hold locks: do not wait for other EOS code.
    fn write(&self, record: &Record<'_>);
}

/// The sink of a thread or of the process.
pub type SharedSink = Arc<dyn Sink>;

static PROCESS: OnceLock<SharedSink> = OnceLock::new();

thread_local! {
    static THREAD: RefCell<Option<SharedSink>> = const { RefCell::new(None) };
    static WRITING: Cell<bool> = const { Cell::new(false) };
}

/// Set the sink of the process, for every thread without its own. Only the first call
/// counts.
pub fn install(sink: SharedSink) {
    let _ = PROCESS.set(sink);
}

/// The sink the calling thread writes to.
#[must_use]
pub fn current() -> Option<SharedSink> {
    THREAD
        .with_borrow(Clone::clone)
        .or_else(|| PROCESS.get().cloned())
}

/// Set the sink of the calling thread until it ends, for a thread that serves one owner.
pub fn attach(sink: SharedSink) {
    let replaced = THREAD.with_borrow_mut(|current| current.replace(sink));
    drop(replaced);
}

/// Run `f` with `sink` for the messages of this thread, and put the former one back
/// afterwards, also after a panic.
pub fn with_sink<R>(sink: Option<SharedSink>, f: impl FnOnce() -> R) -> R {
    struct Restore(Option<SharedSink>);
    impl Drop for Restore {
        fn drop(&mut self) {
            let sink = self.0.take();
            let replaced = THREAD.with_borrow_mut(|current| std::mem::replace(current, sink));
            drop(replaced);
        }
    }
    let _restore = Restore(THREAD.with_borrow_mut(|current| std::mem::replace(current, sink)));
    f()
}

/// `logger.log(level, message)`: the function behind the macros of this crate.
#[track_caller]
pub fn log(level: Level, module: &'static str, message: Arguments<'_>) {
    struct Writing;
    impl Drop for Writing {
        fn drop(&mut self) {
            WRITING.set(false);
        }
    }
    impl Writing {
        fn start() -> Self {
            WRITING.set(true);
            Self
        }
    }
    if WRITING.get() {
        return;
    }
    let Some(sink) = current() else { return };
    let asking = Writing::start();
    let enabled = sink.enabled(level);
    drop(asking);
    if !enabled {
        return;
    }
    let location = Location::caller();
    // Formatted before the mark is set: a value may log while it is written.
    let text = message.to_string();
    let _writing = Writing::start();
    sink.write(&Record {
        level,
        module,
        message: &text,
        location,
    });
}

/// `logger.debug(message)`: the module, then the arguments of `format!`.
#[macro_export]
macro_rules! debug {
    ($module:expr, $($message:tt)+) => {
        $crate::log($crate::Level::Debug, $module, ::std::format_args!($($message)+))
    };
}

/// `logger.info(message)`: the module, then the arguments of `format!`.
#[macro_export]
macro_rules! info {
    ($module:expr, $($message:tt)+) => {
        $crate::log($crate::Level::Info, $module, ::std::format_args!($($message)+))
    };
}

/// `logger.warning(message)`: the module, then the arguments of `format!`.
#[macro_export]
macro_rules! warning {
    ($module:expr, $($message:tt)+) => {
        $crate::log($crate::Level::Warning, $module, ::std::format_args!($($message)+))
    };
}

/// `logger.error(message)`: the module, then the arguments of `format!`.
#[macro_export]
macro_rules! error {
    ($module:expr, $($message:tt)+) => {
        $crate::log($crate::Level::Error, $module, ::std::format_args!($($message)+))
    };
}

/// A message that [`capture`] kept.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Entry {
    /// The level.
    pub level: Level,
    /// The Python module below `akkudoktoreos`.
    pub module: &'static str,
    /// The formatted message.
    pub message: String,
}

struct Capture {
    level: Level,
    entries: Mutex<Vec<Entry>>,
}

impl Sink for Capture {
    fn enabled(&self, level: Level) -> bool {
        level >= self.level
    }

    fn write(&self, record: &Record<'_>) {
        self.entries
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .push(Entry {
                level: record.level,
                module: record.module,
                message: record.message.to_owned(),
            });
    }
}

/// For tests: run `f` and return its messages of `level` and above, in their order.
pub fn capture<R>(level: Level, f: impl FnOnce() -> R) -> (R, Vec<Entry>) {
    let sink = Arc::new(Capture {
        level,
        entries: Mutex::new(Vec::new()),
    });
    let result = with_sink(Some(sink.clone()), f);
    let entries = std::mem::take(&mut *sink.entries.lock().unwrap_or_else(PoisonError::into_inner));
    (result, entries)
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fmt;

    /// Counts how often it is formatted, and logs while it is.
    struct Noisy<'a>(&'a Cell<u32>);
    impl fmt::Display for Noisy<'_> {
        fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
            self.0.set(self.0.get() + 1);
            warning!("inner", "formatting");
            f.write_str("value")
        }
    }

    #[test]
    fn a_message_is_formatted_only_for_a_sink_that_takes_its_level() {
        let count = Cell::new(0);
        warning!("a", "{}", Noisy(&count));
        assert_eq!(count.get(), 0);
        let ((), entries) = capture(Level::Info, || {
            debug!("a", "{}", Noisy(&count));
            assert_eq!(count.get(), 0);
            info!("a", "{} {}", Noisy(&count), 1.5);
        });
        assert_eq!(count.get(), 1);
        let messages: Vec<_> = entries
            .iter()
            .map(|e| (e.level.name(), e.module, e.message.as_str()))
            .collect();
        assert_eq!(
            messages,
            [
                ("WARNING", "inner", "formatting"),
                ("INFO", "a", "value 1.5")
            ]
        );
    }

    #[test]
    fn a_sink_that_logs_does_not_call_itself_and_scopes_end_with_a_panic() {
        struct Echo(Mutex<u32>);
        impl Sink for Echo {
            fn enabled(&self, _: Level) -> bool {
                // Without an end if it came back here.
                error!("sink", "asked");
                true
            }
            fn write(&self, _: &Record<'_>) {
                let mut count = self.0.lock().unwrap();
                *count += 1;
                // Waits for the lock for ever if it came back here.
                error!("sink", "again");
            }
        }
        let echo = Arc::new(Echo(Mutex::new(0)));
        let sink = Some(echo.clone() as SharedSink);
        let failed = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| {
            with_sink(sink, || {
                error!("a", "one");
                error!("a", "two");
                std::panic::resume_unwind(Box::new(()));
            });
        }));
        assert!(failed.is_err() && current().is_none());
        assert_eq!(*echo.0.lock().unwrap(), 2);
    }
}
