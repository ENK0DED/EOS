//! The seam of `lifespan(app)` of `server/eos.py` and of uvicorn's lifespan protocol
//! (`uvicorn/lifespan/on.py`, `Server._serve`).
//!
//! The crates of the handlers give the steps ([`Lifespan`]); this module runs them in
//! the order of the reference, registers the jobs of the retention manager as the
//! reference does and runs its tick loop, and stops them again:
//!
//! - startup: `setup_eos_config(get_config(init=True))` unless the configuration exists
//!   (`config_initialized()`), `set_cache_folder(...)`, `singletons_init()`,
//!   `await load_eos_state()`, the retention manager (`shutdown_timeout=10`) with
//!   [`LIFESPAN_JOBS`] in their order, `asyncio.create_task(manager.run(
//!   activation_condition=config_eos_ready))`;
//! - shutdown: the task cancelled and awaited (its exception ignored),
//!   `await save_eos_state()`, and `await stop_eosdash()` even if that failed.
//!
//! The announcement on the network (`MdnsAnnouncement`) and the restart in the same process
//! at the very end (`restart_in_place`) are the server's, not steps of this module.
//!
//! With [`Pins`] (a frozen test server) the manager is handed to the control routes and
//! its tick loop does not run (`QuietRetentionManager` of `parity/rest/harness.py`).

use std::future::Future;
use std::sync::Arc;

use tokio::sync::watch;
use tokio::task::JoinHandle;

use crate::log::{Level, LogRecord, LogSink};
use crate::parity::Pins;
use crate::retention::{
    Condition, ConfigGetter, JobFn, MonotonicClock, PyException, PyNum, RetentionManager, RunEnd,
    tokio_sleeper,
};

/// The jobs `lifespan` registers, in their order: name, interval setting, the fallback
/// interval (`300.0` where the reference passes none) and the setting of the delay of the
/// first run.
pub const LIFESPAN_JOBS: [(&str, &str, PyNum, Option<&str>); 7] = [
    (
        "supervise_eosdash",
        "server/eosdash_supervise_interval_sec",
        PyNum::Float(5.0),
        None,
    ),
    (
        "autosave_config",
        "general/config_save_interval_sec",
        PyNum::Float(300.0),
        None,
    ),
    (
        "cache_clear",
        "cache/cleanup_interval",
        PyNum::Float(300.0),
        None,
    ),
    (
        "save_measurements",
        "database/autosave_interval_sec",
        PyNum::Float(300.0),
        None,
    ),
    (
        "save_predictions",
        "database/autosave_interval_sec",
        PyNum::Float(300.0),
        None,
    ),
    (
        "compact_eos_database",
        "database/compaction_interval_sec",
        PyNum::Float(300.0),
        None,
    ),
    (
        "manage_energy",
        "ems/interval",
        PyNum::Float(300.0),
        Some("ems/startup_delay"),
    ),
];

/// `RetentionManager(..., shutdown_timeout=10)`.
pub const SHUTDOWN_TIMEOUT: PyNum = PyNum::Int(10);
/// `run(tick_interval=5.0, activation_check_interval=5.0)` (the defaults).
pub const TICK_INTERVAL: PyNum = PyNum::Float(5.0);
/// See [`TICK_INTERVAL`].
pub const ACTIVATION_CHECK_INTERVAL: PyNum = PyNum::Float(5.0);

/// The steps of the lifespan, given by the crates of the handlers. A `def` step
/// ([`JobFn::Sync`]) runs on the event loop as the reference calls it, not in the
/// thread pool.
#[derive(Clone)]
pub struct Lifespan {
    /// `config_initialized()`.
    pub config_initialized: Arc<dyn Fn() -> bool + Send + Sync>,
    /// `setup_eos_config(get_config(init=True))`.
    pub setup_config: JobFn,
    /// `set_cache_folder(None if cache_path is None else cache_path / "numba")`.
    pub set_cache_folder: JobFn,
    /// `singletons_init()`.
    pub singletons_init: JobFn,
    /// `await load_eos_state()`.
    pub load_eos_state: JobFn,
    /// `get_config().get_nested_value`.
    pub config_getter: ConfigGetter,
    /// The functions of [`LIFESPAN_JOBS`], in that order.
    pub jobs: [JobFn; 7],
    /// `config_eos_ready`.
    pub config_eos_ready: Condition,
    /// `await save_eos_state()`.
    pub save_eos_state: JobFn,
    /// `await stop_eosdash()`.
    pub stop_eosdash: JobFn,
}

async fn step(step: &JobFn) -> Result<(), PyException> {
    match step {
        JobFn::Sync(call) => call(),
        JobFn::Async(call) => call().await,
    }
}

/// The lifespan after its startup: the retention manager and its tick loop.
pub struct Started {
    /// The retention manager.
    pub manager: RetentionManager,
    stop: watch::Sender<bool>,
    task: Option<JoinHandle<RunEnd>>,
}

/// The startup of `lifespan` (up to its `yield`).
///
/// # Errors
///
/// The exception of a step, or the `ValueError` of a registration.
pub async fn startup(
    lifespan: &Lifespan,
    clock: MonotonicClock,
    log: Arc<dyn LogSink>,
    pins: Option<&Pins>,
) -> Result<Started, PyException> {
    if !(lifespan.config_initialized)() {
        step(&lifespan.setup_config).await?;
    }
    step(&lifespan.set_cache_folder).await?;
    step(&lifespan.singletons_init).await?;
    step(&lifespan.load_eos_state).await?;
    let manager =
        RetentionManager::new(lifespan.config_getter.clone(), SHUTDOWN_TIMEOUT, clock, log);
    for ((name, attr, fallback, delay), func) in LIFESPAN_JOBS.iter().zip(lifespan.jobs.iter()) {
        manager
            .register(name, func.clone(), attr, *fallback, None, *delay)
            .map_err(|error| error.error)?;
    }
    let (stop, stopped) = watch::channel(false);
    let task = if let Some(pins) = pins {
        pins.set_retention_manager(manager.clone());
        None
    } else {
        let running = manager.clone();
        let condition = lifespan.config_eos_ready.clone();
        let cancelled = stopped.clone();
        let sleeper = tokio_sleeper(stopped);
        Some(tokio::spawn(async move {
            // A task cancelled before it first runs never enters `manager.run`.
            if *cancelled.borrow() {
                return RunEnd::Cancelled;
            }
            running
                .run(
                    TICK_INTERVAL,
                    Some(condition),
                    ACTIVATION_CHECK_INTERVAL,
                    &sleeper,
                )
                .await
        }))
    };
    Ok(Started {
        manager,
        stop,
        task,
    })
}

/// The shutdown of `lifespan` (after its `yield`). The cancellation reaches the tick
/// loop at its next sleep; a loop whose task has not run yet does not start.
///
/// # Errors
///
/// The exception of `stop_eosdash`, else of `save_eos_state`.
pub async fn shutdown(started: Started, lifespan: &Lifespan) -> Result<(), PyException> {
    let _ = started.stop.send(true);
    if let Some(task) = started.task {
        // `asyncio.gather(task, return_exceptions=True)`.
        let _ = task.await;
    }
    let saved = step(&lifespan.save_eos_state).await;
    step(&lifespan.stop_eosdash).await?;
    saved
}

/// `uvicorn.config.STARTUP_FAILURE`: the exit status after a failed startup.
pub const STARTUP_FAILURE: i32 = 3;

/// uvicorn's `Server._serve` around `serve`: the lifespan startup with its log lines, the
/// server (`serve`, given the manager), the lifespan shutdown. Starlette answers an
/// exception of a step with `lifespan.startup.failed` or `lifespan.shutdown.failed`,
/// whose message (the traceback in the reference, the exception here) uvicorn logs.
///
/// # Errors
///
/// [`STARTUP_FAILURE`] when the startup failed (the server does not start).
pub async fn serve_with_lifespan<F, Fut>(
    lifespan: &Lifespan,
    clock: MonotonicClock,
    log: Arc<dyn LogSink>,
    pins: Option<&Pins>,
    serve: F,
) -> Result<(), i32>
where
    F: FnOnce(RetentionManager) -> Fut,
    Fut: Future<Output = ()>,
{
    log.log(LogRecord::uvicorn(
        Level::Info,
        "Waiting for application startup.",
    ));
    let started = match startup(lifespan, clock, log.clone(), pins).await {
        Ok(started) => started,
        Err(error) => {
            log.log(LogRecord::uvicorn_error(
                &format!("{}: {}", error.class, error.str()),
                &error.class,
                &error.str(),
            ));
            log.log(LogRecord::uvicorn(
                Level::Error,
                "Application startup failed. Exiting.",
            ));
            return Err(STARTUP_FAILURE);
        }
    };
    log.log(LogRecord::uvicorn(
        Level::Info,
        "Application startup complete.",
    ));
    serve(started.manager.clone()).await;
    log.log(LogRecord::uvicorn(
        Level::Info,
        "Waiting for application shutdown.",
    ));
    match shutdown(started, lifespan).await {
        Ok(()) => log.log(LogRecord::uvicorn(
            Level::Info,
            "Application shutdown complete.",
        )),
        Err(error) => {
            log.log(LogRecord::uvicorn_error(
                &format!("{}: {}", error.class, error.str()),
                &error.class,
                &error.str(),
            ));
            log.log(LogRecord::uvicorn(
                Level::Error,
                "Application shutdown failed. Exiting.",
            ));
        }
    }
    Ok(())
}
