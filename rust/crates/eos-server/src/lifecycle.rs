//! Retention intervals and lifecycle operations for the single-owner service.
//!
//! The longest waits of a stop follow one after the other: 30 s for the running requests
//! (`eos_http::wire::ServerConfig::shutdown_timeout`), 10 s for the background jobs
//! (`eos_http::lifespan::SHUTDOWN_TIMEOUT`) and [`SAVE_TIMEOUT`]. Together they stay below
//! the 60 s that the container settings grant.
use crate::{
    installation::{integer, text},
    runtime::Application,
    worker::Worker,
};
use eos_config::config::ConfigEos;
use eos_http::{
    eosredirect::{self, ServerSettings},
    lifespan::{LIFESPAN_JOBS, Lifespan},
    log::Level,
    retention::{Condition, JobFn, PyException},
};
use eos_logging::Logger;
use eos_pydantic::value::Value;
use std::{collections::BTreeMap, sync::Arc, time::Duration};
use tokio::sync::watch;

/// The reference grants 5 s each to the measurements and the predictions and some seconds
/// to EOSdash. Here one thread owns all stores and may still be busy with a run.
const SAVE_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq)]
pub(crate) enum Exit {
    Stop,
    Restart {
        data: Option<String>,
        config: Option<String>,
    },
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
enum Operation {
    Load,
    Save,
    Autosave,
    Clear,
    Measurements,
    Predictions,
    Compact,
    Schedule,
}

impl Application {
    /// `save_eos_state`: a configuration change may still be waiting for its periodic
    /// save, and the configuration decides whether it is saved automatically at all. The
    /// measurements come before the predictions, as they cannot be read again. A part that
    /// fails is logged and does not prevent the others.
    fn save_for_exit(&mut self) {
        let config = self.autosave_settings().is_ok();
        let mut stores = self.data.stores();
        for (part, saved, failure) in [
            ("configuration", config, "Cannot save the configuration."),
            (
                "measurements",
                stores.save_measurements().is_ok(),
                "Could not save EOS measurements before shutdown or restart.",
            ),
            (
                "predictions",
                stores.save_predictions().is_ok(),
                "Could not save EOS predictions before shutdown or restart.",
            ),
            (
                "cache",
                stores.save_cache().is_ok(),
                "Could not save EOS cache before shutdown or restart.",
            ),
        ] {
            self.monitor.saved(part, saved);
            if !saved {
                self.log.event(Level::Error, failure);
            }
        }
    }

    fn autosave_settings(&mut self) -> Result<(), PyException> {
        self.config.autosave().map_err(failed)
    }

    fn perform(&mut self, job: Operation) -> Result<(), PyException> {
        if self.monitor.draining() && !matches!(job, Operation::Save) {
            return Ok(());
        }
        let context = self
            .pins
            .as_ref()
            .map(eos_http::parity::Pins::context)
            .unwrap_or_default();
        eos_time::context::with_context(context, || {
            let mut changes = crate::services::RunChanges::default();
            let _schedule = matches!(job, Operation::Schedule).then(|| self.monitor.scheduled());
            let result = match job {
                Operation::Load => self.data.stores().load().map_err(failed),
                Operation::Save => {
                    self.save_for_exit();
                    // At most two seconds, for the last messages to the broker.
                    self.close_adapters();
                    Ok(())
                }
                Operation::Autosave => self.autosave_settings(),
                Operation::Clear => {
                    eos_cache::filestore::cache_clear(&self.data.cache, false).map_err(failed)
                }
                Operation::Measurements => {
                    let result = self.data.stores().save_measurements().map_err(failed);
                    self.monitor.saved("measurements", result.is_ok());
                    result
                }
                Operation::Predictions => {
                    let result = self.data.stores().save_predictions().map_err(failed);
                    self.monitor.saved("predictions", result.is_ok());
                    result
                }
                Operation::Compact => self.data.stores().compact().map_err(failed),
                Operation::Schedule => self.scheduled_run(&mut changes).map_err(failed),
            };
            self.finish(changes, None);
            result
        })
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
    let ready = JobFn::Sync(Arc::new(|| Ok(())));
    let operation = |job| {
        let worker = worker.clone();
        JobFn::Async(Arc::new(move || {
            let owner = worker.clone();
            Box::pin(async move {
                owner
                    .call(move |app| app.perform(job))
                    .await
                    .map_err(|_| failed("Service unavailable"))?
            })
        }))
    };
    let owner = worker.clone();
    let save = JobFn::Async(Arc::new(move || {
        let (owner, log) = (owner.clone(), log.clone());
        Box::pin(async move {
            // The owner may be busy with a run that does not end in time. It keeps the
            // operation in its queue, so what it still finishes is saved.
            let saving = owner.call(|app| app.perform(Operation::Save));
            match tokio::time::timeout(SAVE_TIMEOUT, saving).await {
                Ok(saved) => saved.map_err(|_| failed("Service unavailable"))?,
                Err(_) => {
                    owner.monitor.saved("measurements", false);
                    log.event(
                        Level::Error,
                        "The save of the EOS state did not end in time, EOS goes on without \
                         waiting for it.",
                    );
                    Ok(())
                }
            }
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
            operation(Operation::Autosave),
            operation(Operation::Clear),
            operation(Operation::Measurements),
            operation(Operation::Predictions),
            operation(Operation::Compact),
            operation(Operation::Schedule),
        ],
        config_eos_ready: Condition::Sync(Arc::new(|| Ok(true))),
        save_eos_state: save,
        stop_eosdash: ready,
    }
}
