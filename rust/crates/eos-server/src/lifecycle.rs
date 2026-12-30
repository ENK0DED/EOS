//! Retention intervals and lifecycle operations for the single-owner service.
//!
//! The longest waits of a stop follow one after the other: 30 s for the running requests
//! (`eos_http::wire::ServerConfig::shutdown_timeout`), 10 s for the background jobs
//! (`eos_http::lifespan::SHUTDOWN_TIMEOUT`) and [`Limits`]. Together they stay below
//! the 60 s that the container settings grant. [`crate::watchdog`] ends a stop that takes
//! longer nevertheless.
use crate::{
    checkpoint::{Part, Saved, Scope},
    installation::{integer, text},
    runtime::Application,
    worker::Worker,
};
use eos_config::config::ConfigEos;
use eos_http::{
    eosredirect::{self, ServerSettings},
    lifespan::{LIFESPAN_JOBS, Lifespan},
    log::{Level, LogRecord, LogSink},
    retention::{Condition, JobFn, PyException},
};
use eos_logging::Logger;
use eos_pydantic::value::Value;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::watch;

/// The longest time for each part of a save, and the time between the answer to a restart
/// and the stop.
#[derive(Clone, Copy)]
pub(crate) struct Limits {
    pub(crate) configuration: Duration,
    pub(crate) measurements: Duration,
    pub(crate) predictions: Duration,
    pub(crate) cache: Duration,
    pub(crate) restart: Duration,
}

impl Default for Limits {
    fn default() -> Self {
        Self {
            configuration: Duration::from_secs(3),
            measurements: Duration::from_secs(5),
            predictions: Duration::from_secs(5),
            cache: Duration::from_secs(2),
            restart: Duration::from_secs(5),
        }
    }
}

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Exit {
    /// SIGTERM or the shutdown endpoint.
    Stop,
    /// SIGINT alone, which ends the process with another status.
    Interrupt,
    Restart {
        data: Option<String>,
        config: Option<String>,
    },
}

impl Exit {
    /// Whether the server stops for good.
    pub(crate) fn is_stop(&self) -> bool {
        matches!(self, Self::Stop | Self::Interrupt)
    }
}

#[derive(Clone)]
pub(crate) struct Settings {
    pub(crate) server: ServerSettings,
    pub(crate) slot_seconds: i64,
    pub(crate) port: Option<i64>,
    /// `None` in the fixture process, which announces nothing.
    pub(crate) mdns: Option<eos_mdns::Settings>,
    data_folder: Option<String>,
    config_folder: Option<String>,
    timings: BTreeMap<&'static str, Value>,
}

impl Settings {
    pub(crate) fn initial() -> Self {
        Self {
            server: ServerSettings::defaults(Arc::new(|| "127.0.0.1".into())),
            slot_seconds: 3600,
            port: None,
            mdns: None,
            data_folder: None,
            config_folder: None,
            timings: BTreeMap::new(),
        }
    }

    /// A restart keeps the active folders.
    pub(crate) fn restart(&self) -> Exit {
        Exit::Restart {
            data: self.data_folder.clone(),
            config: self.config_folder.clone(),
        }
    }

    pub(crate) fn read(c: &ConfigEos, offline: bool) -> Self {
        let timings = LIFESPAN_JOBS
            .iter()
            .flat_map(|&(_, interval, _, delay)| std::iter::once(interval).chain(delay))
            .filter_map(|key| c.get_nested_value(key).ok().map(|value| (key, value)))
            .collect();
        Self {
            server: ServerSettings {
                host: text(c, "server/host"),
                eosdash_host: text(c, "server/eosdash_host"),
                eosdash_port: integer(c, "server/eosdash_port"),
                eosdash_public_url: text(c, "server/eosdash_public_url"),
                host_ip: if offline {
                    Arc::new(|| "127.0.0.1".into())
                } else {
                    Arc::new(eosredirect::get_host_ip)
                },
            },
            slot_seconds: integer(c, "optimization/interval_sec").unwrap_or(3600),
            port: integer(c, "server/port"),
            mdns: (!offline).then(|| crate::mdns::settings(c)),
            data_folder: text(c, "general/data_folder_path"),
            config_folder: text(c, "general/config_folder_path"),
            timings,
        }
    }
}

fn failed(e: impl std::fmt::Display) -> PyException {
    PyException::new("RuntimeError", &e.to_string())
}

#[derive(Copy, Clone)]
pub(crate) enum Operation {
    Load,
    /// The last operation before the process ends: the predictions, which only the owner can
    /// save, and what else has to be closed on its thread.
    Exit,
    Autosave,
    Clear,
    Measurements,
    Predictions,
    Compact,
    Schedule,
}

impl Application {
    pub(crate) fn perform(&mut self, job: Operation) -> Result<(), PyException> {
        let context = self
            .pins
            .as_ref()
            .map(eos_http::parity::Pins::context)
            .unwrap_or_default();
        eos_time::context::with_context(context, || {
            let mut changes = crate::services::RunChanges::default();
            let _schedule = matches!(job, Operation::Schedule).then(|| self.monitor.scheduled());
            let scope = match job {
                Operation::Schedule | Operation::Compact => Scope::Everything,
                _ => Scope::Nothing,
            };
            let result = self.while_offered(scope, true, |app| match job {
                Operation::Load => app.data.stores().load().map_err(failed),
                Operation::Autosave => app.config.autosave().map_err(failed),
                Operation::Clear => {
                    eos_cache::filestore::cache_clear(&app.data.cache, false).map_err(failed)
                }
                Operation::Measurements => app.data.stores().save_measurements().map_err(failed),
                Operation::Predictions => app.data.stores().save_predictions().map_err(failed),
                Operation::Exit => {
                    // What the last run still changed after it had offered its state.
                    if app.config.autosave().is_err() {
                        app.monitor.saved("configuration", false);
                    }
                    if !app.data.measurement.is_saved()
                        && app.data.stores().save_measurements().is_err()
                    {
                        app.monitor.saved("measurements", false);
                    }
                    let result = app.data.stores().save_predictions().map_err(failed);
                    // At most two seconds, for the last messages to the broker.
                    app.close_adapters();
                    result
                }
                // A record of the offer that is written later would undo its compaction.
                Operation::Compact if !app.data.measurement.is_saved() => {
                    Err(failed("The measurements could not be saved"))
                }
                Operation::Compact => app.data.stores().compact().map_err(failed),
                Operation::Schedule => app.scheduled_run(&mut changes).map_err(failed),
            });
            self.finish(changes, None);
            result
        })
    }
}

/// Saves the parts of the state. None of them waits for a long operation of the owner except
/// the predictions, which that operation may be changing.
struct Saver {
    owner: Worker<Application>,
    log: Arc<Logger>,
    limits: Limits,
}

impl Saver {
    /// Saves one part, by the owner or from its checkpoint, whichever is possible first.
    async fn part(&self, part: Part) -> Result<(), PyException> {
        let job = match part {
            Part::Configuration => Operation::Autosave,
            Part::Measurements => Operation::Measurements,
        };
        tokio::select! {
            biased;
            saved = self.owner.call_while_awaited(move |app| app.perform(job)) => {
                saved.map_err(|_| failed("Service unavailable"))?
            }
            saved = self.owner.monitor.checkpoint.save(part) => match saved {
                Saved::Done => Ok(()),
                Saved::Edited => {
                    self.log.event(
                        Level::Warning,
                        "The configuration file was edited, the current configuration is not saved.",
                    );
                    Ok(())
                }
                Saved::Failed(reason) => Err(failed(reason)),
            }
        }
    }

    async fn predictions(&self, job: Operation) -> Result<(), PyException> {
        self.owner
            .call_while_awaited(move |app| app.perform(job))
            .await
            .map_err(|_| failed("Service unavailable"))?
    }

    async fn cache(&self) -> Result<(), PyException> {
        if self.owner.monitor.checkpoint.save_cache().await {
            Ok(())
        } else {
            Err(failed("The cache index could not be saved"))
        }
    }

    /// `save_eos_state`: a configuration change may still be waiting for its periodic
    /// save, and the configuration decides whether it is saved automatically at all. The
    /// measurements come before the predictions, as they cannot be read again. A part that
    /// fails or takes too long is logged and does not prevent the others.
    async fn all(&self, predictions: Operation) {
        let limits = self.limits;
        self.within(
            limits.configuration,
            "configuration",
            self.part(Part::Configuration),
            [
                "Cannot save the configuration.",
                "The save of the configuration did not end in time, EOS goes on without \
                 waiting for it.",
            ],
        )
        .await;
        self.within(
            limits.measurements,
            "measurements",
            self.part(Part::Measurements),
            [
                "Could not save EOS measurements before shutdown or restart.",
                "The save of the measurements did not end in time, EOS goes on without waiting \
                 for it.",
            ],
        )
        .await;
        self.within(
            limits.predictions,
            "predictions",
            self.predictions(predictions),
            [
                "Could not save EOS predictions before shutdown or restart.",
                "The save of the predictions did not end in time, EOS goes on without waiting \
                 for it.",
            ],
        )
        .await;
        self.within(
            limits.cache,
            "cache",
            self.cache(),
            [
                "Could not save EOS cache before shutdown or restart.",
                "The save of the cache did not end in time, EOS goes on without waiting for it.",
            ],
        )
        .await;
    }

    async fn within(
        &self,
        limit: Duration,
        part: &'static str,
        save: impl Future<Output = Result<(), PyException>>,
        [failure, late]: [&'static str; 2],
    ) {
        let record = match tokio::time::timeout(limit, save).await {
            Ok(Ok(())) => None,
            Ok(Err(e)) => Some(LogRecord::exception_while(failure, &e.class, &e.str())),
            Err(_) => Some(LogRecord::loguru(Level::Error, late)),
        };
        self.owner.monitor.saved(part, record.is_none());
        if let Some(record) = record {
            self.log.log(record);
        }
    }

    /// The rest of an accepted restart: save, then answer, then stop after a pause in which
    /// a stop can still replace the restart. It goes on without the client.
    async fn restart(self: Arc<Self>, receipt: crate::monitor::Operation) {
        let (saved, answer) = tokio::sync::oneshot::channel();
        tokio::spawn(async move {
            self.all(Operation::Predictions).await;
            drop(receipt);
            let _ = saved.send(());
            let monitor = &self.owner.monitor;
            // A stop ends the pause.
            let _ = tokio::time::timeout(self.limits.restart, monitor.restart_due()).await;
            monitor.restart_now();
        });
        let _ = answer.await;
    }
}

/// Register the same periodic operations as the Python server. Configuration,
/// caches and providers are constructed together on the owner thread. The web
/// build is served in-process so it has no child process to supervise or stop.
pub(crate) fn lifespan(
    worker: &Worker<Application>,
    settings: watch::Receiver<Settings>,
    log: Arc<Logger>,
) -> Lifespan {
    lifespan_with(worker, settings, log, Limits::default())
}

pub(crate) fn lifespan_with(
    worker: &Worker<Application>,
    settings: watch::Receiver<Settings>,
    log: Arc<Logger>,
    limits: Limits,
) -> Lifespan {
    let ready = JobFn::Sync(Arc::new(|| Ok(())));
    let operation = |job| {
        let worker = worker.clone();
        JobFn::Async(Arc::new(move || {
            let owner = worker.clone();
            Box::pin(async move {
                owner
                    .call(move |app| {
                        // The save of the stop follows.
                        if app.monitor.draining() {
                            return Ok(());
                        }
                        app.perform(job)
                    })
                    .await
                    .map_err(|_| failed("Service unavailable"))?
            })
        }))
    };
    let saver = Arc::new(Saver {
        owner: worker.clone(),
        log,
        limits,
    });
    let save = |part: Option<Part>, name: &'static str| {
        let saver = saver.clone();
        JobFn::Async(Arc::new(move || {
            let saver = saver.clone();
            Box::pin(async move {
                if saver.owner.monitor.draining() {
                    return Ok(());
                }
                let result = match part {
                    Some(part) => saver.part(part).await,
                    None => saver.predictions(Operation::Predictions).await,
                };
                saver.owner.monitor.saved(name, result.is_ok());
                result
            })
        }))
    };
    // The jobs keep the saver. The worker does not, or its handles would keep each other.
    let restart = Arc::downgrade(&saver);
    let _ = worker.restart.set(Arc::new(move |receipt| {
        let saver = restart.upgrade();
        Box::pin(async move {
            if let Some(saver) = saver {
                saver.restart(receipt).await;
            }
        })
    }));
    let last = saver.clone();
    let exit = JobFn::Async(Arc::new(move || {
        let saver = last.clone();
        Box::pin(async move {
            // The time of the background jobs is over.
            saver.owner.monitor.cancel();
            saver.all(Operation::Exit).await;
            Ok(())
        })
    }));
    Lifespan {
        config_initialized: Arc::new(|| true),
        setup_config: ready.clone(),
        set_cache_folder: ready.clone(),
        singletons_init: ready.clone(),
        load_eos_state: operation(Operation::Load),
        config_getter: Arc::new(move |key| {
            settings
                .borrow()
                .timings
                .get(key)
                .cloned()
                .ok_or_else(|| PyException::new("KeyError", key))
        }),
        jobs: [
            ready.clone(),
            save(Some(Part::Configuration), "configuration"),
            operation(Operation::Clear),
            save(Some(Part::Measurements), "measurements"),
            save(None, "predictions"),
            operation(Operation::Compact),
            operation(Operation::Schedule),
        ],
        config_eos_ready: Condition::Sync(Arc::new(|| Ok(true))),
        save_eos_state: exit,
        stop_eosdash: ready,
    }
}
