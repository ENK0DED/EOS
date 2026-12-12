//! Process state the reference reads implicitly: clock, local time zones, zone data.
//!
//! Python keeps these in globals: the system clock (`datetime.datetime.now`), the
//! local zone of pendulum (`pendulum.set_local_timezone`, else detected from `TZ` and
//! `/etc` by `pendulum/tz/local_timezone.py:_get_unix_timezone`), the local zone of
//! the C library (`TZ`, used by naive `datetime` methods, `time.tzname` and
//! `dateutil.tz.tzlocal`) and `zoneinfo.TZPATH`. The port keeps them in a
//! thread-local [`Context`]; [`with_context`] overrides it for a closure, which the
//! golden tests use to pin the values the recorder pinned.

use std::cell::RefCell;
use std::sync::Arc;

use crate::error::PyResult;
use crate::tzdb::TzSource;
use crate::zoneinfo::ZoneData;

/// Implicit inputs of the reference.
#[derive(Clone, Debug)]
pub struct Context {
    /// Zone data source (`zoneinfo.TZPATH`).
    pub tz_source: TzSource,
    /// Key of pendulum's local zone, as `pendulum.set_local_timezone(Timezone(key))`
    /// sets it. `None`: detect it like `_get_unix_timezone`.
    pub pendulum_local: Option<String>,
    /// Key of the C library's local zone (`TZ`). `None`: detect from `TZ` / `/etc/localtime`.
    pub system_local: Option<String>,
    /// Frozen clock: microseconds since 1970-01-01 UTC. `None`: the system clock.
    pub now_us: Option<i64>,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            tz_source: TzSource::System,
            pendulum_local: None,
            system_local: None,
            now_us: None,
        }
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

/// Current time in microseconds since 1970-01-01 UTC (`datetime.datetime.now(UTC)`).
pub fn now_us() -> i64 {
    if let Some(us) = current().now_us {
        return us;
    }
    let now = std::time::SystemTime::now();
    match now.duration_since(std::time::UNIX_EPOCH) {
        Ok(d) => i64::try_from(d.as_micros()).unwrap_or(i64::MAX),
        Err(e) => -i64::try_from(e.duration().as_micros()).unwrap_or(i64::MAX),
    }
}

/// The C library's local zone: `None` is UTC (no zone data, as glibc without `TZ` file).
pub fn system_zone() -> PyResult<Option<(String, Arc<ZoneData>)>> {
    let ctx = current();
    let key = match ctx.system_local {
        Some(k) => Some(k),
        None => std::env::var("TZ")
            .ok()
            .map(|k| k.trim_start_matches(':').to_owned()),
    };
    match key {
        Some(k) if k == "UTC" || k.is_empty() => Ok(None),
        Some(k) => Ok(crate::tzdb::lookup(&ctx.tz_source, &k).ok().map(|d| (k, d))),
        None => {
            let link = std::fs::canonicalize("/etc/localtime").ok();
            let key = link
                .as_ref()
                .and_then(|p| p.to_str())
                .and_then(|p| p.split_once("zoneinfo/").map(|(_, k)| k.to_owned()));
            Ok(key.and_then(|k| crate::tzdb::lookup(&ctx.tz_source, &k).ok().map(|d| (k, d))))
        }
    }
}
