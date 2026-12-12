//! Process state the reference reads implicitly: environment, clock, and the values
//! Python fixes once per process.
//!
//! Python keeps these in globals:
//!
//! - the environment variables `TZ` and `TZDIR`, which glibc reads once
//!   ([`crate::clib`]) and pendulum's local zone detection reads
//!   (`pendulum/tz/local_timezone.py:_get_unix_timezone`);
//! - the system clock, read by `datetime.datetime.now()`, `time.time()` and
//!   `time.localtime()` each time they are called;
//! - values fixed at import: `time.tzname`, `time.timezone`, `time.altzone`,
//!   `time.daylight` (`Modules/timemodule.c:init_timezone`, with the clock then) and
//!   the year of dateutil's default parser (`parserinfo._year`,
//!   `time.localtime().tm_year` when `dateutil.parser` is imported);
//! - caches: pendulum's local zone (`_local_timezone`, detected once, then kept), its
//!   mock (`pendulum.set_local_timezone`), and the `FixedTimezone` instances of
//!   `pendulum.tz.fixed_timezone` (identity matters to `datetime.astimezone`);
//! - `zoneinfo.TZPATH`.
//!
//! The port keeps them in a [`Context`], current per thread; [`with_context`]
//! overrides it for a closure. Contexts made with [`Context::same_process`] share one
//! [`Process`]: its values are computed on first use, from the context's start clock.
//! [`Clock::Advancing`] moves the clock at every read, so the number of reads matters as
//! in Python (`to_datetime("12:00")` reads it once per format it tries).
//!
//! pendulum's detection reads the files below `/` as it does (`_get_unix_timezone`); a
//! zone it reads with `Timezone.from_file` (`TZ` naming a file, a plain
//! `/etc/localtime`) has no key ([`crate::tz::Zone::key`]).
//!
//! Not modelled: the identity of zones after `Timezone.clear_cache()` (one zone per key,
//! as in a process that never clears the cache), and changes of the environment after
//! the first read other than through a new context.

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, OnceLock};

use crate::clib::{CSource, CZone, TimeModule};
use crate::error::PyResult;
use crate::tz::Tz;
use crate::tzdb::TzSource;

/// The environment variables the reference reads.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Environ {
    /// `TZ`, `None`: unset.
    pub tz: Option<String>,
    /// `TZDIR`, `None`: unset.
    pub tzdir: Option<String>,
}

impl Environ {
    /// The environment of this process.
    pub fn of_process() -> Environ {
        Environ {
            tz: std::env::var("TZ").ok(),
            tzdir: std::env::var("TZDIR").ok(),
        }
    }

    /// `TZ` set to `tz`, `TZDIR` unset.
    pub fn tz(tz: &str) -> Environ {
        Environ {
            tz: Some(tz.to_owned()),
            tzdir: None,
        }
    }
}

/// The clock: microseconds since 1970-01-01 UTC.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Clock {
    /// The system clock.
    System,
    /// Always the same instant.
    Frozen(i64),
    /// `start`, then `step` microseconds later at every read.
    Advancing {
        /// First value.
        start: i64,
        /// Increment per read.
        step: i64,
    },
}

/// The values computed once per process (see the module documentation).
#[derive(Debug, Default)]
pub struct Process {
    reads: AtomicI64,
    c_zone: OnceLock<PyResult<Arc<CZone>>>,
    time_module: OnceLock<PyResult<TimeModule>>,
    parser_year: OnceLock<PyResult<i64>>,
    local_zone: Mutex<Option<Tz>>,
    fixed: Mutex<HashMap<i64, Tz>>,
}

/// Implicit inputs of the reference.
#[derive(Clone, Debug)]
pub struct Context {
    /// Zone data source of `zoneinfo` (`zoneinfo.TZPATH`) and of the C library
    /// ([`TzSource::Bundled`]: relative `TZ` names from the compiled-in `tzdata`, as with
    /// `TZDIR` set to the package's `zoneinfo` folder).
    pub tz_source: TzSource,
    /// pendulum's mocked local zone (`pendulum.set_local_timezone(Timezone(key))`).
    /// `None`: detected like `_get_unix_timezone`, once per process.
    pub pendulum_local: Option<String>,
    /// Environment of the process.
    pub environ: Environ,
    /// Clock.
    pub clock: Clock,
    /// The clock when the process imported `time` and `dateutil.parser`.
    pub start_us: i64,
    process: Arc<Process>,
}

impl Default for Context {
    fn default() -> Self {
        Self::new(TzSource::System, Environ::of_process(), Clock::System)
    }
}

fn system_clock() -> i64 {
    let now = std::time::SystemTime::now();
    match now.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_micros()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_micros()).unwrap_or(i64::MAX),
    }
}

impl Context {
    /// A fresh process with this zone source, environment and clock; it starts now
    /// (the first value of the clock, which this does not count as a read).
    pub fn new(tz_source: TzSource, environ: Environ, clock: Clock) -> Context {
        let start_us = match clock {
            Clock::System => system_clock(),
            Clock::Frozen(t) | Clock::Advancing { start: t, .. } => t,
        };
        Context {
            tz_source,
            pendulum_local: None,
            environ,
            clock,
            start_us,
            process: Arc::new(Process::default()),
        }
    }

    /// This context in the process of `other` (its start, caches and clock reads).
    pub fn same_process(mut self, other: &Context) -> Context {
        self.process = Arc::clone(&other.process);
        self.start_us = other.start_us;
        self
    }

    /// Reads the clock (one call of `time.time()` or `datetime.now()`).
    pub fn read_clock(&self) -> i64 {
        let n = self.process.reads.fetch_add(1, Ordering::Relaxed);
        match self.clock {
            Clock::System => system_clock(),
            Clock::Frozen(t) => t,
            Clock::Advancing { start, step } => start.saturating_add(step.saturating_mul(n)),
        }
    }

    /// How often the clock was read in this process.
    pub fn clock_reads(&self) -> i64 {
        self.process.reads.load(Ordering::Relaxed)
    }

    fn c_source(&self) -> CSource {
        match self.tz_source {
            TzSource::System => CSource::System(self.environ.tzdir.clone()),
            TzSource::Bundled => CSource::Bundled,
        }
    }

    /// The C library's zone after `tzset`.
    ///
    /// # Errors
    ///
    /// See [`CZone::load`].
    pub fn c_zone(&self) -> PyResult<Arc<CZone>> {
        self.process
            .c_zone
            .get_or_init(|| CZone::load(self.environ.tz.as_deref(), &self.c_source()).map(Arc::new))
            .clone()
    }

    /// `time.tzname`, `time.timezone`, `time.altzone`, `time.daylight`.
    ///
    /// # Errors
    ///
    /// See [`CZone::time_module`] (Python would fail to start).
    pub fn time_module(&self) -> PyResult<TimeModule> {
        self.process
            .time_module
            .get_or_init(|| {
                self.c_zone()?
                    .time_module(crate::pyint::floor_div(self.start_us, 1_000_000))
            })
            .clone()
    }

    /// `parserinfo._year` of dateutil's default parser.
    ///
    /// # Errors
    ///
    /// Those of `time.localtime()` at the start.
    pub fn parser_year(&self) -> PyResult<i64> {
        self.process
            .parser_year
            .get_or_init(|| {
                let tm = self
                    .c_zone()?
                    .localtime(crate::pyint::floor_div(self.start_us, 1_000_000))?;
                Ok(i64::from(tm.year))
            })
            .clone()
    }

    /// pendulum's `_local_timezone` cache: the detected zone, computed by `detect` once
    /// it succeeds.
    pub(crate) fn local_zone(&self, detect: impl FnOnce() -> PyResult<Tz>) -> PyResult<Tz> {
        if let Some(tz) = self.process.local_zone.lock().ok().and_then(|g| g.clone()) {
            return Ok(tz);
        }
        let tz = detect()?;
        if let Ok(mut g) = self.process.local_zone.lock() {
            g.get_or_insert_with(|| tz.clone());
        }
        Ok(tz)
    }

    /// `pendulum.tz._tz_cache`: the `FixedTimezone` of `fixed_timezone(offset)`.
    pub(crate) fn fixed_zone(&self, offset: i64, make: impl FnOnce() -> Tz) -> Tz {
        let Ok(mut cache) = self.process.fixed.lock() else {
            return make();
        };
        cache.entry(offset).or_insert_with(make).clone()
    }
}

thread_local! {
    static CONTEXT: RefCell<Context> = RefCell::new(Context::default());
}

/// The context of this thread.
pub fn current() -> Context {
    CONTEXT.with(|c| c.borrow().clone())
}

/// Runs `f` with `ctx` as the context of this thread, restoring the previous one after.
pub fn with_context<T>(ctx: Context, f: impl FnOnce() -> T) -> T {
    struct Restore(Option<Context>);
    impl Drop for Restore {
        fn drop(&mut self) {
            if let Some(prev) = self.0.take() {
                CONTEXT.with(|c| *c.borrow_mut() = prev);
            }
        }
    }
    let prev = CONTEXT.with(|c| std::mem::replace(&mut *c.borrow_mut(), ctx));
    let _restore = Restore(Some(prev));
    f()
}

/// Replaces the context of this thread.
pub fn set(ctx: Context) {
    CONTEXT.with(|c| *c.borrow_mut() = ctx);
}

/// One read of the clock of the current context, in microseconds since 1970-01-01 UTC.
pub fn now_us() -> i64 {
    current().read_clock()
}
