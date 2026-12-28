//! Retention intervals and lifecycle operations for the single-owner service.
use crate::{
    installation::{integer, text},
    runtime::Application,
    worker::Worker,
};
use eos_config::config::ConfigEos;
use eos_http::{
    eosredirect::{self, ServerSettings},
    lifespan::{LIFESPAN_JOBS, Lifespan},
    retention::{Condition, JobFn, PyException},
};
use eos_pydantic::value::Value;
use std::{collections::BTreeMap, sync::Arc};
use tokio::sync::watch;

#[derive(Clone)]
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
    intervals: BTreeMap<&'static str, Value>,
}

impl Settings {
    pub(crate) fn initial() -> Self {
        Self {
            server: ServerSettings::defaults(Arc::new(|| "127.0.0.1".into())),
            slot_seconds: 3600,
            port: None,
            intervals: BTreeMap::new(),
        }
    }

    pub(crate) fn read(c: &ConfigEos, offline: bool) -> Self {
        let intervals = LIFESPAN_JOBS
            .iter()
            .filter_map(|&(_, key, _)| c.get_nested_value(key).ok().map(|value| (key, value)))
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
            intervals,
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
    Persist,
    Compact,
    Schedule,
}

impl Application {
    // `save_eos_state`: a configuration change may still be waiting for its periodic
    // save. The configuration decides whether it is saved automatically at all.
    pub(crate) fn save_for_exit(&mut self) -> Result<(), PyException> {
        if self.autosave_settings().is_err() {
            // The remaining state must be saved nevertheless.
            self.log.event(
                eos_http::log::Level::Error,
                "Cannot save the configuration.",
            );
        }
        self.data.stores().save().map_err(failed)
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
                    let saved = self.save_for_exit();
                    // At most two seconds, for the last messages to the broker.
                    self.close_adapters();
                    saved
                }
                Operation::Autosave => self.autosave_settings(),
                Operation::Clear => {
                    eos_cache::filestore::cache_clear(&self.data.cache, false).map_err(failed)
                }
                Operation::Persist => self.data.stores().save_database().map_err(failed),
                Operation::Compact => self.data.stores().compact().map_err(failed),
                Operation::Schedule => self.scheduled_run(&mut changes).map_err(failed),
            };
            if matches!(job, Operation::Persist | Operation::Save) {
                self.monitor.saved(result.is_ok());
            }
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
    Lifespan {
        config_initialized: Arc::new(|| true),
        setup_config: ready.clone(),
        set_cache_folder: ready.clone(),
        singletons_init: ready.clone(),
        load_eos_state: operation(Operation::Load),
        config_getter: Arc::new(move |key| {
            settings
                .borrow()
                .intervals
                .get(key)
                .cloned()
                .ok_or_else(|| PyException::new("KeyError", key))
        }),
        jobs: [
            ready.clone(),
            operation(Operation::Autosave),
            operation(Operation::Clear),
            operation(Operation::Persist),
            operation(Operation::Compact),
            operation(Operation::Schedule),
        ],
        config_eos_ready: Condition::Sync(Arc::new(|| Ok(true))),
        save_eos_state: operation(Operation::Save),
        stop_eosdash: ready,
    }
}
