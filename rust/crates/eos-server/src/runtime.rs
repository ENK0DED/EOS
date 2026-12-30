//! The shared owner of the EOS endpoints and periodic operations.
use crate::lifecycle::{Exit, Settings};
use crate::{
    admin,
    checkpoint::Scope,
    configrest,
    installation::{Installation, integer, text},
    services::{Connections, Notifications, RunChanges, Stoppable},
    worker::{Outside, Probe, Service},
};
use eos_adapter::{Adapter, HomeAssistant};
use eos_commonsettings::runtime::{FixedEnvironment, Runtime};
use eos_config::{
    classes::Sections,
    config::{ConfigEos, Inputs, SystemHost},
};
use eos_data::{DataError, measurement::Measurement};
use eos_ems::{EnergyManagement, Mode, RunOptions};
use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::{Kind, RouteRow},
    log::Level,
    parity::Pins,
    problem::{HttpException, Raised},
    request::Request,
};
use eos_legacy::Legacy;
use eos_logging::Logger;
use eos_optimization::devices::ResourceRegistry;
use eos_prediction::Prediction;
use eos_presencerest::Profiles;
use eos_pydantic::value::{Dict, Value};
use eos_requests::{Fixtures, Network, Transport};
use eos_time::{datetime::DateTime, tz::TzArg};
use std::{io, sync::Arc};
use tokio::sync::watch;

mod diagnostics;
mod identification;
mod models;
mod overview;
mod publication;

pub(crate) const NATIVE_ROUTES: &[RouteRow] = &[
    (
        "GET",
        "/v1/runtime",
        "runtime_status",
        Kind::Async,
        false,
        false,
    ),
    (
        "GET",
        "/v1/operations/{id}",
        "operation_status",
        Kind::Async,
        false,
        false,
    ),
    (
        "GET",
        "/v1/thermal/identification/{zone}",
        "identify_zone",
        Kind::Async,
        false,
        false,
    ),
    (
        "GET",
        crate::home::PATH,
        "homeassistant_home",
        Kind::Sync,
        false,
        false,
    ),
    ("GET", "/v1/models", "models", Kind::Async, false, false),
    (
        "POST",
        "/v1/models/{id}/{action}",
        "model_action",
        Kind::Async,
        true,
        false,
    ),
    (
        "GET",
        "/v1/energy-management/workload",
        "planning_workload",
        Kind::Async,
        false,
        false,
    ),
];

// Observe the clock without creating a run or changing the EMS start slot.
fn planning_workload(config: &ConfigEos) -> HandlerResult {
    let zone = text(config, "general/timezone").map_or(TzArg::Local, TzArg::Name);
    let now = DateTime::now(&zone).map_err(internal)?;
    let estimate = eos_ems::workload(config, &now);
    let body = serde_json::json!({
        "control_slots": estimate.control_slots,
        "tail_slots": estimate.tail_slots,
        "forecast_slots": estimate.forecast_slots,
        "cycle_slots": estimate.cycle_slots,
        "warnings": estimate.warnings,
        "errors": estimate.errors,
    });
    Ok(Reply::Response(eos_http::response::Response::json_bytes(
        200,
        serde_json::to_vec(&body).map_err(internal)?,
        &[("cache-control", "no-store")],
    )))
}

/// Notes the import of a former storage while the configuration is read, and passes on.
struct ConfigurationLog {
    log: Arc<Logger>,
    storage_imported: std::sync::atomic::AtomicBool,
}

impl eos_log::Sink for ConfigurationLog {
    fn enabled(&self, level: eos_log::Level) -> bool {
        level >= eos_log::Level::Warning
    }

    fn write(&self, record: &eos_log::Record<'_>) {
        if record.message == eos_config::configmigrate::STORAGE_UPGRADE {
            self.storage_imported
                .store(true, std::sync::atomic::Ordering::Relaxed);
        }
        eos_log::Sink::write(self.log.as_ref(), record);
    }
}

pub(crate) struct Application {
    pub(crate) monitor: crate::monitor::Monitor,
    pub(crate) config: ConfigEos,
    pub(crate) data: Installation,
    pub(crate) pins: Option<Pins>,
    pub(crate) log: Arc<Logger>,
    settings: watch::Sender<Settings>,
    published: publication::Publication,
    settings_generation: u64,
    /// The published settings, see [`ConfigEos::in_effect`].
    settings_text: Option<Arc<str>>,
    /// The settings of the file that the monitor knows.
    stored_text: Option<Arc<str>>,
    log_generation: u64,
    stop: watch::Sender<Option<Exit>>,
    started: String,
    supervisor_token: Option<String>,
    profiles: Arc<Profiles>,
    archive: eos_livepv::Archive,
    price_models: eos_liveprices::PriceModels,
    weather: eos_solar::WeatherStatus,
    presence_fit: std::rc::Rc<std::cell::RefCell<eos_presencerest::PresenceFit>>,
    ems: EnergyManagement,
    diagnostics: eos_diagnostics::Diagnostics,
    connections: Connections,
    legacy: Legacy,
    resources: ResourceRegistry,
}

fn io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
}

/// The stage in which the last run failed; the current one is idle again by then.
fn failed_stage(ems: &EnergyManagement) -> &'static str {
    ems.failure()
        .map_or(ems.stage(), |failure| failure.stage)
        .as_str()
}

fn internal(_: impl std::fmt::Debug) -> Raised {
    Raised::other("RuntimeError", "EOS service operation failed")
}

fn server_defaults(c: &mut ConfigEos) -> io::Result<()> {
    let host = text(c, "server/host").unwrap_or_else(|| "127.0.0.1".into());
    let port = integer(c, "server/port").unwrap_or(8503);
    for (key, value) in [
        ("server/host", Value::from(host.clone())),
        ("server/port", Value::from(port)),
        ("server/eosdash_host", Value::from(host)),
        ("server/eosdash_port", Value::from(port + 1)),
    ] {
        if matches!(c.get_nested_value(key).map_err(io_error)?, Value::None) {
            c.set_nested_value(key, &value).map_err(io_error)?;
        }
    }
    Ok(())
}

impl Application {
    /// End the connection of the MQTT adapter; the broker then shows EOS as offline.
    pub(crate) fn close_adapters(&mut self) {
        self.connections.adapter.close();
    }

    pub(crate) fn open(
        inputs: Inputs,
        pins: Option<Pins>,
        log: Arc<Logger>,
        settings: watch::Sender<Settings>,
        stop: watch::Sender<Option<Exit>>,
    ) -> io::Result<Self> {
        let offline = pins.is_some();
        let started = admin::timestamp(None).map_err(io_error)?;
        let cwd = inputs.cwd.clone();
        let root = inputs.package_root.clone();
        let token = inputs
            .environ
            .iter()
            .find(|(k, _)| k == "SUPERVISOR_TOKEN")
            .map(|(_, v)| v.clone());
        let transport: Arc<dyn Transport + Send + Sync> = if offline {
            Arc::new(Fixtures::from_env().map_err(io_error)?)
        } else {
            Arc::new(Network::new())
        };
        let monitor = crate::monitor::Monitor::default();
        let transport: Arc<dyn Transport + Send + Sync> = Arc::new(Stoppable {
            transport,
            monitor: monitor.clone(),
        });
        let supervisor_token = token.clone();
        let broker: Arc<dyn eos_mqtt::Connect> = if offline {
            Arc::new(eos_mqtt::Unreachable::default())
        } else {
            Arc::new(eos_mqtt::Network::default())
        };
        let (running, checkpoint) = (monitor.clone(), monitor.checkpoint.clone());
        let (filter, learned) = (log.clone(), std::sync::atomic::AtomicU64::new(u64::MAX));
        let adapter = Adapter::new(token.clone(), broker, crate::services::broker_log())
            .stopped_by(Arc::new(move || running.cancelled()))
            .reporting(Arc::new(move |config, measurement| {
                // An entity can hold the address or the token of the next request. If this
                // fails, nothing can be written either.
                let generation = config.settings_generation();
                if learned.swap(generation, std::sync::atomic::Ordering::Relaxed) != generation {
                    let _ = filter.learn(config);
                }
                checkpoint.refresh(config, measurement);
            }));
        let mut sections = Sections::live(&inputs);
        let profiles = Profiles::install(&inputs, &mut sections);
        sections.providers.homeassistant = adapter.runtime(transport.clone());
        sections.providers.adapter_provider_ids = Arc::new(eos_adapter::ProviderIds);
        sections.providers.prediction_provider_ids = Arc::new(eos_prediction::ProviderIds);
        let mut runtime = Runtime::system();
        let reports = Arc::new(ConfigurationLog {
            log: log.clone(),
            storage_imported: false.into(),
        });
        runtime.ems = Some(adapter.ems_runtime());
        runtime.environment = Arc::new(FixedEnvironment(
            inputs
                .environ
                .iter()
                .map(|(k, v)| (k.clone(), v.into()))
                .collect(),
        ));
        let mut config = eos_log::with_sink(Some(reports.clone()), || {
            ConfigEos::new(
                inputs,
                sections,
                Arc::new(SystemHost),
                runtime,
                &Dict::new(),
            )
        })
        .map_err(io_error)?;
        if !offline && let Some(user) = text(&config, "server/run_as_user") {
            crate::launch::check_account(&user)?;
        }
        log.update(&config).map_err(io_error)?;
        server_defaults(&mut config)?;
        let mut data = Installation::open(&config, &cwd).map_err(io_error)?;
        if !data.measurement.sequence.db_enabled()
            && text(&config, "database/provider").as_deref() == Some("SQLite")
        {
            log.event(
                Level::Error,
                "Database open failed. Continuing without database storage.",
            );
        }
        let mut ems = EnergyManagement::default();
        ems.package_root = root.into();
        ems.frozen_search = offline;
        ems.cache = data.cache.clone();
        let p = &mut data.prediction;
        let price_models =
            eos_liveprices::register_with_models(p, (!offline).then(|| transport.clone()))
                .map_err(io_error)?;
        let weather = eos_solar::register_with_status(p).map_err(io_error)?;
        eos_solar::register_akkudoktor(p, eos_livepv::remote_akkudoktor).map_err(io_error)?;
        let archive = eos_livepv::register(
            p,
            |lat, lon| Ok(eos_solar::sky(lat, lon)?.turbidity),
            move |transport, base, token_override, id| {
                HomeAssistant::new(transport, token.as_deref()).pv_entity(base, token_override, id)
            },
        )
        .map_err(io_error)?;
        archive.bind_storage(&config).map_err(io_error)?;
        let presence_fit =
            eos_presencerest::register_with_status(p, ems.presence.clone()).map_err(io_error)?;
        p.check_registration().map_err(io_error)?;
        if offline {
            eos_presencerest::open_fixture_store(&config, &ems.presence).map_err(io_error)?;
        }
        let (cache, frozen) = (data.cache.clone(), pins.clone());
        data.saves_without_owner(&monitor.checkpoint, move || {
            let context = frozen.as_ref().map(Pins::context).unwrap_or_default();
            eos_time::context::with_context(context, || {
                eos_cache::filestore::cache_save(&cache).is_ok()
            })
        })?;
        let connections = Connections {
            monitor: monitor.clone(),
            adapter,
            cache: data.cache.clone(),
            transport,
            log: log.clone(),
            notifications: if offline {
                Notifications::with_sender(log.clone(), monitor.clone(), |_| {
                    Err("no network".to_owned())
                })?
            } else {
                Notifications::start(log.clone(), monitor.clone())?
            },
            wait: if offline {
                |_| {}
            } else {
                |s| std::thread::sleep(std::time::Duration::from_secs(s))
            },
        };
        settings.send_replace(Settings::read(&config, offline));
        let generation = config.settings_generation();
        monitor.observe_run(ems.run_times());
        monitor.set("started_at", serde_json::json!(started));
        monitor.set(
            "settings_unreadable",
            serde_json::json!(config.load_error().is_some()),
        );
        monitor.set(
            "storage_imported",
            serde_json::json!(
                reports
                    .storage_imported
                    .load(std::sync::atomic::Ordering::Relaxed)
            ),
        );
        let unsupported = !offline && connections.transport.check_environment().is_err();
        monitor.set("network_unsupported", serde_json::json!(unsupported));
        if unsupported {
            log.event(Level::Warning,"Online providers require direct access. Check proxy, custom CA and automatic credential settings.");
        }
        monitor.set(
            "database_failed",
            serde_json::json!(
                !data.measurement.sequence.db_enabled()
                    && text(&config, "database/provider").as_deref() == Some("SQLite")
            ),
        );
        monitor.set(
            "writable",
            serde_json::json!(
                data.writable()
                    && config
                        .config_file_on_disk()
                        .and_then(|p| p.parent().map(crate::installation::writable))
                        .unwrap_or(false)
            ),
        );
        monitor.set(
            "solar",
            serde_json::json!(!offline && eos_solar::assets_ready()),
        );
        monitor.set(
            "utc_fallback",
            serde_json::json!(text(&config, "general/timezone").is_none()),
        );
        let mut app = Self {
            monitor,
            started,
            supervisor_token,
            config,
            data,
            ems,
            diagnostics: eos_diagnostics::Diagnostics::default(),
            connections,
            settings,
            published: publication::Publication::default(),
            settings_generation: generation,
            settings_text: None,
            stored_text: None,
            log_generation: generation,
            stop,
            pins,
            log,
            archive,
            price_models,
            weather,
            presence_fit,
            profiles,
            legacy: Legacy::default(),
            resources: ResourceRegistry::default(),
        };
        app.commit(publication::Outcome::Startup);
        Ok(app)
    }

    /// The restart or shutdown endpoint. It answers without the owner, which can be busy with
    /// a run. A restart saves the state before the answer and stops the server after a pause,
    /// see [`crate::lifecycle`]. Every stop saves the state once more at its end: a new
    /// process starts only after this one.
    fn control(&self, name: &'static str) -> (&'static str, Probe) {
        let restart = name == "fastapi_admin_server_restart_post";
        let settings = self.settings.subscribe();
        let (stop, monitor, log) = (self.stop.clone(), self.monitor.clone(), self.log.clone());
        let probe = Arc::new(move || {
            let exit = if restart {
                settings.borrow().restart()
            } else {
                Exit::Stop
            };
            // A restart does not replace a stop, but a stop replaces a restart.
            if !stop.send_if_modified(|current| {
                let accepted = !restart || current.is_none();
                if accepted {
                    *current = Some(exit);
                }
                accepted
            }) {
                return Err(HttpException::new(503, "Server stopping").into());
            }
            if !restart {
                monitor.restart_now();
            }
            monitor.drain();
            log.event(Level::Info, name);
            Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![
                (
                    "message".into(),
                    Value::from(if restart {
                        "Restarting EOS..."
                    } else {
                        "Stopping EOS..."
                    }),
                ),
                ("pid".into(), Value::from(i64::from(std::process::id()))),
            ]))))
        });
        (name, probe)
    }

    /// Offers the unsaved state to the jobs that save it, for the time of an operation that
    /// can take long. `changes` tells whether it changes something.
    pub(crate) fn while_offered<R>(
        &mut self,
        scope: Scope,
        changes: bool,
        operation: impl FnOnce(&mut Self) -> R,
    ) -> R {
        let checkpoint = self.monitor.checkpoint.clone();
        let measurement = &mut self.data.measurement;
        let offer = checkpoint.open(scope, changes, &mut self.config, measurement);
        let result = operation(self);
        drop(offer);
        checkpoint.note(&mut self.config, &mut self.data.measurement);
        result
    }

    fn dispatch(
        &mut self,
        row: &'static RouteRow,
        request: Request,
        changes: &mut RunChanges,
    ) -> HandlerResult {
        let path = row.1;
        if row.2 == "identify_zone" {
            return self.identify_zone(request.path_param("zone").unwrap_or_default());
        }
        if row.2 == "planning_workload" {
            return planning_workload(&self.config);
        }
        if path.starts_with("/v1/models") {
            return self.models(row, &request);
        }
        if path.starts_with("/v1/admin/") {
            return self.data.stores().handle(row.2);
        }
        if path.starts_with("/v1/energy-management/reports") {
            return self.reports(row, &request);
        }
        let config = &mut self.config;
        if path.starts_with("/v1/config") {
            return configrest::handle_with_logger(row, request, config, Some(&self.log));
        }
        if path.starts_with("/v1/logging/") {
            return eos_logging::handle(row, request, config);
        }
        if path.starts_with("/v1/prediction/pv-adaptive/") {
            return eos_livepv::handle(
                row,
                request,
                &mut eos_livepv::State {
                    config,
                    archive: &self.archive,
                },
            );
        }
        if path.starts_with("/v1/thermal/") || path.starts_with("/v1/profile") {
            return eos_presencerest::handle(
                row,
                request,
                &mut eos_presencerest::State {
                    config,
                    profiles: &self.profiles,
                    presence: Some(&self.ems.presence),
                },
            );
        }
        let measurement = &mut self.data.measurement;
        let prediction = &mut self.data.prediction;
        let ems = &mut self.ems;
        if path.starts_with("/v1/measurement/") {
            return eos_measurementrest::handle(
                row,
                request,
                &mut eos_measurementrest::State {
                    config,
                    measurement,
                    ems,
                },
            );
        }
        if path.starts_with("/v1/prediction/")
            || matches!(
                path,
                "/strompreis" | "/gesamtlast" | "/gesamtlast_simple" | "/pvforecast"
            )
        {
            let mut runtime = Forecast {
                ems,
                changes,
                connections: &mut self.connections,
                archive: &self.archive,
            };
            return eos_predictionrest::handle(
                row,
                request,
                &mut eos_predictionrest::State {
                    config,
                    measurement,
                    prediction,
                    runtime: &mut runtime,
                    modules: eos_solar::modules,
                    inverters: eos_solar::inverters,
                },
            );
        }
        let mut run = changes.track(prediction, &mut self.connections);
        let result = eos_emsrest::handle(
            row,
            request,
            &mut eos_emsrest::State {
                config,
                measurement,
                ems,
                services: &mut run,
                legacy: &mut self.legacy,
                resources: &mut self.resources,
            },
        );
        if result.is_err()
            && !self.monitor.cancelled()
            && row.0 == "POST"
            && matches!(
                path,
                "/v1/energy-management/run" | "/v1/optimize" | "/optimize"
            )
        {
            self.log.ems_error(failed_stage(ems));
        }
        result
    }

    pub(crate) fn scheduled_run(&mut self, changes: &mut RunChanges) -> eos_ems::Result<()> {
        let mut run = changes.track(&mut self.data.prediction, &mut self.connections);
        let mut services = eos_emsrest::with_legacy(&mut run, &mut self.legacy);
        let result = self
            .ems
            .run_mut(
                &mut self.config,
                &mut self.data.measurement,
                &mut services,
                &RunOptions::default(),
            )
            .map(drop);
        // The services hold parts of the application until here.
        drop(services);
        if result.is_err() && !self.monitor.cancelled() {
            self.log.ems_error(failed_stage(&self.ems));
        }
        self.report_run(true);
        result
    }

    pub(crate) fn finish(
        &mut self,
        changes: RunChanges,
        response: Option<(&RouteRow, &HandlerResult)>,
    ) {
        let settings_changed = self.config.settings_generation() != self.settings_generation;
        self.refresh(settings_changed);
        self.commit(publication::Outcome::Finished {
            settings_changed,
            changes,
            response,
        });
    }

    fn refresh(&mut self, changed: bool) {
        if !self.ems.log.is_empty() {
            self.log.ems_diagnostics(&self.ems.log);
            self.ems.log.clear();
        }
        let generation = self.config.settings_generation();
        if changed {
            self.monitor.set(
                "utc_fallback",
                serde_json::json!(text(&self.config, "general/timezone").is_none()),
            );
            self.settings
                .send_replace(Settings::read(&self.config, self.pins.is_some()));
            self.settings_generation = generation;
        }
        // A refresh failure must not mask a handler or job result. Retry only
        // the unapplied work, and report a failure once per settings change.
        if self.log_generation != generation {
            if self.log.update(&self.config).is_ok() {
                self.log_generation = generation;
            } else if changed {
                self.log
                    .event(Level::Error, "Logging settings refresh failed.");
            }
        }
        if self.data.refresh(&self.config).is_err() && changed {
            self.log.event(
                Level::Error,
                "Storage settings refresh failed. Keeping previous stores.",
            );
        }
    }
}

impl Service for Application {
    fn monitor(&self) -> crate::monitor::Monitor {
        self.monitor.clone()
    }
    fn health(&self) -> Probe {
        let settings = self.settings.subscribe();
        admin::probe_with_completion(
            self.ems.run_times(),
            self.started.clone(),
            crate::startup::EOS_VERSION.into(),
            self.pins.clone(),
            move || settings.borrow().slot_seconds,
            self.published.completion(),
        )
    }
    fn probes(&self) -> Vec<(&'static str, Probe)> {
        let mut probes = self.published.probes();
        probes.push(self.control("fastapi_admin_server_restart_post"));
        probes.push(self.control("fastapi_admin_server_shutdown_post"));
        probes
    }
    fn outside(&mut self, row: &'static RouteRow) -> Option<Outside> {
        let answer = match row.1 {
            "/v1/homeassistant/location" => crate::location::handle,
            crate::home::PATH => crate::home::handle,
            _ => return None,
        };
        let access =
            eos_adapter::adapter_access(&self.config, self.supervisor_token.as_deref()).ok();
        let transport = self.connections.transport.clone();
        Some(Box::new(move || answer(access, transport.as_ref())))
    }
    fn handle(&mut self, row: &'static RouteRow, request: Request) -> HandlerResult {
        let context = self.pins.as_ref().map(Pins::context).unwrap_or_default();
        eos_time::context::with_context(context, || {
            let mut changes = RunChanges::default();
            let reply = self.while_offered(scope(row), row.0 != "GET", |app| {
                app.dispatch(row, request, &mut changes)
            });
            let reply = self.diagnose(reply);
            if row.0 != "GET" && self.pins.is_none() {
                // Only the compiled operation name. Never include request fields, identifiers or URLs.
                self.log.event(
                    if reply.is_err() {
                        Level::Warning
                    } else {
                        Level::Info
                    },
                    row.2,
                );
            }
            if row.2 == "fastapi_admin_database_save_post" {
                self.monitor.saved("measurements", reply.is_ok());
                if reply.is_ok() {
                    self.monitor.saved("predictions", true);
                }
            }
            if row.2 == "fastapi_config_file_put" && reply.is_ok() {
                self.monitor.saved("configuration", true);
            }
            self.finish(changes, Some((row, &reply)));
            reply
        })
    }
}

/// What another thread can save during a request. Requests that do not wait for the network
/// and compute little are named here, every other one offers everything.
fn scope(row: &RouteRow) -> Scope {
    let (method, path) = (row.0, row.1);
    let below = |prefixes: &[&str]| prefixes.iter().any(|prefix| path.starts_with(prefix));
    let local = [
        "/v1/measurement/",
        "/v1/logging/",
        "/v1/admin/",
        "/v1/profile",
    ];
    let local_reads = ["/v1/prediction/", "/v1/energy-management/"];
    if below(&local) || method == "GET" && below(&local_reads) {
        return Scope::Nothing;
    }
    match path {
        "/v1/config/file" | "/v1/config/reset" | "/v1/config/revert" | "/v1/config/backup" => {
            Scope::Measurements
        }
        _ => Scope::Everything,
    }
}

struct Forecast<'a> {
    ems: &'a mut EnergyManagement,
    changes: &'a mut RunChanges,
    connections: &'a mut Connections,
    archive: &'a eos_livepv::Archive,
}

impl eos_predictionrest::Runtime for Forecast<'_> {
    fn start(&mut self, c: &ConfigEos) -> eos_data::Result<DateTime> {
        self.ems
            .ensure_start_datetime(c)
            .map_err(|_| DataError::runtime("Cannot initialize the EMS slot"))
    }
    fn update(
        &mut self,
        c: &mut ConfigEos,
        m: &mut Measurement,
        p: &mut Prediction,
        force_enable: bool,
        force_update: bool,
    ) -> eos_data::Result<()> {
        let options = RunOptions {
            mode: Some(Mode::Prediction),
            force_enable,
            force_update,
            ..Default::default()
        };
        let mut run = self.changes.track(p, self.connections);
        self.ems
            .run_mut(c, m, &mut run, &options)
            .map(drop)
            .map_err(|error| DataError::new(error.class, error.message))
    }
    fn update_provider(
        &mut self,
        c: &ConfigEos,
        m: &mut Measurement,
        p: &mut Prediction,
        id: &str,
        force_enable: bool,
        force_update: bool,
    ) -> eos_data::Result<()> {
        let mut run = self.changes.track(p, self.connections);
        self.ems
            .update_prediction_provider(c, m, &mut run, id, force_enable, force_update)
            .map_err(|error| DataError::new(error.class, error.message))
    }
    fn plan(&mut self) -> Option<eos_predictionrest::overview::Plan> {
        overview::plan(self.ems)
    }
    fn pv_learning(&mut self) -> Option<Value> {
        overview::learning(self.archive)
    }
    fn absences(&mut self, c: &ConfigEos, now: &DateTime) -> Option<Value> {
        overview::absences(&self.ems.presence, c, now)
    }
}

#[cfg(test)]
#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

#[test]
fn first_forecast_uses_the_interval_configured_after_startup() {
    use eos_http::parity::instant_us;
    let world = support::World::new("first-slot");
    let inputs = world.inputs(
        vec![
            ("EOS_DIR".into(), world.text.clone()),
            ("EOS_CONFIG_DIR".into(), world.text.clone()),
        ],
        Dict::new(),
    );
    let pins = Pins::new(instant_us("2026-09-16T08:20:30.123456Z").unwrap());
    eos_time::context::with_context(pins.context(), || {
        let mut app = Application::open(
            inputs,
            None,
            Arc::new(Logger::new(None)),
            watch::channel(Settings::initial()).0,
            watch::channel(None).0,
        )
        .unwrap();
        app.config
            .set_nested_value("optimization/interval_sec", &Value::from(900))
            .unwrap();
        app.finish(RunChanges::default(), None);
        let slot = app.ems.ensure_start_datetime(&app.config).unwrap();
        assert_eq!(
            slot.int_timestamp().unwrap(),
            instant_us("2026-09-16T08:15:00Z").unwrap() / 1_000_000
        );
    });
}

#[cfg(test)]
mod tests;

#[cfg(test)]
mod settings_tests {
    use super::*;
    use eos_http::{
        eosroutes::ROUTES,
        parity::instant_us,
        problem::{EosProblem, Exception},
    };
    use std::fs;

    fn application(world: &support::World) -> Application {
        with_environment(world, vec![])
    }

    fn with_environment(world: &support::World, mut env: Vec<(String, String)>) -> Application {
        env.push(("EOS_DIR".into(), world.text.clone()));
        env.push(("EOS_CONFIG_DIR".into(), world.text.clone()));
        let inputs = world.inputs(env, Dict::new());
        let log = Arc::new(Logger::new(None));
        eos_log::attach(log.clone());
        Application::open(
            inputs,
            Some(Pins::new(instant_us("2026-09-16T08:20:30Z").unwrap())),
            log,
            watch::channel(Settings::initial()).0,
            watch::channel(None).0,
        )
        .unwrap()
    }

    fn config(app: &mut Application, method: &str, key: &str, body: &str) -> HandlerResult {
        let endpoint = if key.is_empty() {
            "/v1/config"
        } else {
            "/v1/config/{path:path}"
        };
        let row = ROUTES
            .iter()
            .find(|row| row.0 == method && row.1 == endpoint)
            .unwrap();
        app.handle(
            row,
            Request {
                method: method.into(),
                path: endpoint.replace("{path:path}", key),
                path_params: vec![("path".into(), key.into())],
                headers: vec![(b"content-type".to_vec(), b"application/json".to_vec())],
                body: body.as_bytes().into(),
                ..Request::default()
            },
        )
    }

    fn success(reply: HandlerResult) -> serde_json::Value {
        let Reply::Response(response) = reply.unwrap() else {
            panic!("expected config response")
        };
        assert_eq!(response.status, 200);
        serde_json::from_slice(&response.body).unwrap()
    }

    #[test]
    fn a_stop_replaces_a_restart_but_not_the_other_way_round() {
        let world = support::World::new("exit");
        let app = application(&world);
        let requested = app.stop.subscribe();
        let (restart, stop) = (
            "fastapi_admin_server_restart_post",
            "fastapi_admin_server_shutdown_post",
        );
        assert!(app.control(restart).1().is_ok());
        let folder = Some(world.text.clone());
        assert_eq!(
            *requested.borrow(),
            Some(Exit::Restart {
                data: folder.clone(),
                config: folder,
            })
        );
        assert!(app.control(stop).1().is_ok());
        assert!(app.control(restart).1().is_err());
        assert_eq!(*requested.borrow(), Some(Exit::Stop));
    }

    #[test]
    fn failed_log_refresh_preserves_reply_and_broadcast_then_retries() {
        let world = support::World::new("log-retry");
        let mut app = application(&world);
        let mut settings = app.settings.subscribe();
        let blocked = world.root.join("blocked");
        fs::write(&blocked, "file").unwrap();
        let update = r#"{"general":{"data_output_subpath":"blocked"},"logging":{"file_level":"INFO"},
            "optimization":{"interval_sec":900},"database":{"provider":"SQLite"}}"#;
        let result = success(config(&mut app, "PUT", "", update));
        assert_eq!(result["logging"]["file_level"], "INFO");
        assert_eq!(settings.borrow_and_update().slot_seconds, 900);
        assert!(!app.data.measurement.sequence.db_enabled());
        fs::remove_file(&blocked).unwrap();
        success(config(&mut app, "GET", "", ""));
        assert!(!settings.has_changed().unwrap());
        assert!(blocked.join("eos.log").is_file());
    }

    #[test]
    fn nested_logging_callback_failure_restores_section_and_runtime_source() {
        let world = support::World::new("log-rollback");
        let mut app = application(&world);
        fs::write(world.root.join("blocked"), "file").unwrap();
        success(config(
            &mut app,
            "PUT",
            "general/data_output_subpath",
            r#""blocked""#,
        ));
        let before = app.config.runtime_settings().clone();
        let Err(Raised::Problem(problem)) =
            config(&mut app, "PUT", "logging/file_level", r#""INFO""#)
        else {
            panic!("expected a configuration error")
        };
        assert_eq!(problem.status, 400);
        assert_eq!(problem.title, "Error on update of configuration");
        assert_eq!(
            problem.detail,
            "logging/file_level: Could not open the EOS log file"
        );
        assert!(eos_pydantic::value::py_eq(
            app.config.runtime_settings(),
            &before
        ));
        assert!(success(config(&mut app, "GET", "logging/file_level", "")).is_null());
    }

    #[test]
    fn prediction_overview_creates_and_changes_no_file() {
        fn files(folder: &std::path::Path, found: &mut Vec<(std::path::PathBuf, Vec<u8>)>) {
            for entry in fs::read_dir(folder).unwrap() {
                let path = entry.unwrap().path();
                if path.is_dir() {
                    files(&path, found);
                    found.push((path, vec![]));
                } else {
                    // SQLite notes its readers in the shared memory of an open database.
                    let memory = path.extension().is_some_and(|name| name == "db-shm");
                    let content = if memory {
                        vec![]
                    } else {
                        fs::read(&path).unwrap()
                    };
                    found.push((path, content));
                }
            }
            found.sort();
        }
        let world = support::World::new("overview-read-only");
        let mut app = with_environment(
            &world,
            vec![
                ("EOS_DATABASE__PROVIDER".into(), "SQLite".into()),
                ("EOS_LOGGING__FILE_LEVEL".into(), "INFO".into()),
            ],
        );
        let update = r#"{"pvforecast":{"provider":"PVForecastAdaptiveAkkudoktor"},
            "presence":{"provider":"PresenceHistory","zones":{"home":{"measurement_key":"away"}}},
            "measurement":{"channels":{"away":{"quantity":"presence","unit":"1"}}}}"#;
        success(config(&mut app, "PUT", "", update));
        let archive = world.root.join("output/adaptive-pv/rust-sqlite.sqlite3");
        fs::create_dir_all(archive.parent().unwrap()).unwrap();
        fs::write(archive, "").unwrap();
        let stored = world.root.join("presence-absences.json");
        let damaged = r#"{"absences":[{"id":"a","start":"2026-12-24T12:00:00Z","label":["Clinic"],
            "Clinic":1}]}"#;
        fs::write(&stored, damaged).unwrap();
        let overview = |app: &mut Application| {
            let row = ROUTES
                .iter()
                .find(|row| row.1 == "/v1/prediction/overview")
                .unwrap();
            let request = Request {
                method: "GET".into(),
                path: row.1.into(),
                ..Request::default()
            };
            success(app.handle(row, request))
        };
        let (mut before, mut after) = (vec![], vec![]);
        files(&world.root, &mut before);
        let answer = overview(&mut app);
        assert_eq!(answer["notes"][0]["code"], "no_data", "{answer}");
        files(&world.root, &mut after);
        assert_eq!(before, after);

        // With heat the absences are asked for. Then the store moves a damaged file, as for
        // every other reader, and the log says why without its content.
        let heat = r#"{"devices":{"heat_sources":{"pump":{"kind":"heat_pump","max_electric_power_w":2000,
            "zone_ids":["home"],"heat_pump":{"preset":"aira_8"}}}},"thermal":{"zones":{"home":{}}}}"#;
        success(config(&mut app, "PUT", "", heat));
        assert!(stored.is_file());
        let answer = overview(&mut app);
        assert_eq!(
            answer["heat"]["absences"],
            serde_json::json!({"active":null,"next":null}),
            "{answer}"
        );
        assert!(!stored.exists());
        let log = fs::read_to_string(world.root.join("output/eos.log")).unwrap();
        assert!(log.contains("Absence store unreadable"), "{log}");
        assert!(
            log.contains("label: string_type, unknown field: extra_forbidden"),
            "{log}"
        );
        assert!(!log.contains("Clinic"), "{log}");
    }

    #[test]
    fn failed_run_leaves_a_report_that_the_answer_and_the_routes_name() {
        struct Broken(&'static str);
        impl eos_ems::Services for Broken {
            fn raw_series(
                &mut self,
                _: &str,
            ) -> eos_ems::Result<Option<eos_optimization::forecast::RawSeries>> {
                Err(eos_ems::Error::new(self.0, "password=hunter2"))
            }
        }
        fn get(app: &mut Application, path: &str, id: &str, query: &str) -> HandlerResult {
            let row = ROUTES.iter().find(|row| row.1 == path).unwrap();
            let request = Request {
                method: "GET".into(),
                path: path.replace("{report_id}", id),
                path_params: vec![("report_id".into(), id.into())],
                query_string: query.into(),
                ..Request::default()
            };
            app.handle(row, request)
        }
        const LIST: &str = "/v1/energy-management/reports";
        const REPORT: &str = "/v1/energy-management/reports/{report_id}";

        let world = support::World::new("failed-run");
        let mut app = application(&world);
        let settings = r#"{"ems":{"mode":"OPTIMIZATION"},"general":{"latitude":52.520008,"longitude":13.404954},
            "pvforecast":{"homeassistant":{"token":"private-token"}}}"#;
        success(config(&mut app, "PUT", "", settings));
        let fail = |app: &mut Application, class| {
            let options = RunOptions::default();
            let run = app.ems.run_mut(
                &mut app.config,
                &mut app.data.measurement,
                &mut Broken(class),
                &options,
            );
            let error = run.err().unwrap();
            assert_eq!(error.class, class);
            assert_eq!(failed_stage(&app.ems), "OPTIMIZATION");
        };

        // Wrong input needs no report.
        fail(&mut app, "ValueError");
        let error = app.diagnose(Err(Raised::other("ValueError", "text")));
        assert!(matches!(error, Err(Raised::Other(e)) if e.report_id.is_none()));
        assert!(
            success(get(&mut app, LIST, "", ""))
                .as_array()
                .unwrap()
                .is_empty()
        );
        assert!(!world.root.join("output/ems-reports").exists());

        fail(&mut app, "RuntimeError");
        let error = app.diagnose(Err(Raised::other("RuntimeError", "text")));
        let Err(Raised::Other(error)) = error else {
            panic!("expected the error of the run")
        };
        let id = error.report_id.unwrap();
        let problem = eos_http::problem::handle(
            &Raised::Other(Box::new(Exception {
                report_id: Some(id.clone()),
                ..Exception::new("RuntimeError", "text")
            })),
            &Request::default(),
            &eos_http::log::MemoryLog::default(),
        );
        let problem: serde_json::Value = serde_json::from_slice(&problem.body).unwrap();
        assert_eq!(problem["report_id"], id.as_str());
        let report = success(get(&mut app, REPORT, &id, ""));
        assert_eq!(report["report_id"], id.as_str());
        assert_eq!(report["stage"], "OPTIMIZATION");
        assert_eq!(report["algorithm"], "OHMRAKEL42");
        assert_eq!(
            report["config"]["pvforecast"]["homeassistant"]["token"],
            "***"
        );
        let text = report.to_string();
        for private in ["hunter2", "private-token", "52.52", "13.40", &world.text] {
            assert!(!text.contains(private), "{private}");
        }

        // A scheduled run has no answer to add the id to; a problem document takes it too.
        fail(&mut app, "RuntimeError");
        assert!(app.report_run(true).is_some());
        fail(&mut app, "KeyError");
        let problem = EosProblem::new(422, "Planning failed", "text");
        let error = app.diagnose(Err(problem.into()));
        assert!(
            matches!(error, Err(Raised::Problem(p)) if p.report_id.is_some() && p.cause.is_some())
        );
        assert_eq!(
            success(get(&mut app, LIST, "", ""))
                .as_array()
                .unwrap()
                .len(),
            3
        );

        // A folder that cannot be written changes nothing for the caller.
        let folder = world.root.join("output/ems-reports");
        fs::remove_dir_all(&folder).unwrap();
        fs::write(&folder, "").unwrap();
        fail(&mut app, "RuntimeError");
        let error = app.diagnose(Err(Raised::other("RuntimeError", "text")));
        assert!(matches!(error, Err(Raised::Other(e)) if e.report_id.is_none()));
    }

    #[test]
    fn retired_provider_in_saved_settings_uses_sqlite_without_importing_history() {
        let world = support::World::new("retired-provider");
        let file = world.root.join("EOS.config.json");
        let saved = serde_json::json!({
            "general": {"version": support::VERSION},
            "database": {"provider": "LMDB", "keep_duration_h": 120}
        });
        fs::write(&file, saved.to_string()).unwrap();
        let mut app = application(&world);
        assert!(app.data.measurement.sequence.db_enabled());
        assert_eq!(app.data.measurement.sequence.db_keep_hours(), Some(120));
        assert_eq!(
            success(config(&mut app, "GET", "database/provider", "")),
            "SQLite"
        );
        assert_eq!(fs::read_to_string(file).unwrap(), saved.to_string());
        assert!(config(&mut app, "PUT", "database/provider", r#""LMDB""#).is_err());
    }

    #[test]
    fn startup_open_failure_uses_file_fallback_until_restart() {
        let world = support::World::new("db-fallback");
        let blocked = world.root.join("db/sqlitedatabase");
        fs::create_dir_all(blocked.parent().unwrap()).unwrap();
        fs::write(&blocked, "file").unwrap();
        let mut app = with_environment(
            &world,
            vec![
                ("EOS_DATABASE__PROVIDER".into(), "SQLite".into()),
                ("EOS_LOGGING__FILE_LEVEL".into(), "INFO".into()),
            ],
        );
        let file = world.root.join("measurement.json");
        fs::write(&file, "{").unwrap();
        // The start goes on without the broken file, which is kept for a repair.
        app.data.stores().load().unwrap();
        app.finish(RunChanges::default(), None);
        assert!(!file.exists());
        let kept = fs::read_dir(&world.root)
            .unwrap()
            .map(|entry| entry.unwrap())
            .find(|entry| {
                let name = entry.file_name();
                name.to_string_lossy()
                    .starts_with("measurement.json.invalid-")
            })
            .unwrap();
        assert_eq!(fs::read_to_string(kept.path()).unwrap(), "{");
        fs::write(
            &file,
            r#"{"records":[{"date_time":"2026-03-29T01:00:00Z"}]}"#,
        )
        .unwrap();
        app.data.stores().load().unwrap();
        assert!(!app.data.measurement.sequence.db_enabled());
        assert_eq!(app.data.measurement.sequence.len(), 1);
        fs::remove_file(&file).unwrap();
        app.data.stores().save_measurements().unwrap();
        assert!(file.is_file());
        assert_eq!(
            success(config(&mut app, "GET", "database/provider", "")),
            "SQLite"
        );
        fs::remove_file(&blocked).unwrap();
        success(config(&mut app, "GET", "", ""));
        assert!(!app.data.measurement.sequence.db_enabled());
        success(config(&mut app, "PUT", "database/provider", r#""SQLite""#));
        assert!(!app.data.measurement.sequence.db_enabled());
        let log = fs::read_to_string(world.root.join("output/eos.log")).unwrap();
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("Database open failed"))
                .count(),
            1
        );
        assert_eq!(
            log.lines()
                .filter(|line| line.contains("Cannot load measurements, keeping the file as"))
                .count(),
            1
        );
    }

    #[test]
    fn unreadable_stored_records_are_logged_once() {
        use std::os::unix::ffi::OsStrExt;
        let world = support::World::new("db-unreadable");
        let mut app = with_environment(
            &world,
            vec![
                ("EOS_DATABASE__PROVIDER".into(), "SQLite".into()),
                ("EOS_LOGGING__FILE_LEVEL".into(), "INFO".into()),
            ],
        );
        let file = world.root.join("db/sqlitedatabase/data.db");
        let mut disk =
            eos_database::sqlite3::Connection::connect(file.as_os_str().as_bytes()).unwrap();
        for namespace in ["Measurement", "LoadImport"] {
            disk.execute(
                &format!(
                    "INSERT INTO records VALUES ('{namespace}', \
                     CAST('20260916T070000Z' AS BLOB), x'00')"
                ),
                &[],
            )
            .unwrap();
        }
        for _ in 0..2 {
            app.data.stores().load().unwrap();
            app.finish(RunChanges::default(), None);
        }
        let log = fs::read_to_string(world.root.join("output/eos.log")).unwrap();
        for namespace in ["Measurement", "LoadImport"] {
            let text = format!("Skipped 1 unreadable records of database '{namespace}'");
            let lines = log.lines().filter(|line| line.contains(&text));
            assert_eq!(lines.count(), 1, "{namespace}: {log}");
        }
    }

    #[test]
    fn loading_the_cache_does_not_write_its_index() {
        let world = support::World::new("cache-load");
        let mut app = application(&world);
        app.data.stores().save_cache().unwrap();
        let index = world.root.join("cache/cachefilestore.json");
        fs::write(&index, "{ }").unwrap();
        app.data
            .stores()
            .handle("fastapi_admin_cache_load_post")
            .unwrap();
        assert_eq!(fs::read_to_string(&index).unwrap(), "{ }");
    }

    #[test]
    fn storage_edits_are_staged_while_channel_changes_apply_immediately() {
        let world = support::World::new("db-retry");
        let mut app = application(&world);
        let blocked = world.root.join("db/sqlitedatabase");
        success(config(&mut app, "PUT", "database/provider", r#""SQLite""#));
        assert_eq!(
            success(config(&mut app, "GET", "database/provider", "")),
            "SQLite"
        );
        success(config(
            &mut app,
            "PUT",
            "measurement/load_emr_keys",
            r#"["new-meter"]"#,
        ));
        assert!(
            app.data
                .measurement
                .sequence
                .record_class()
                .has_key("new-meter")
        );
        assert!(
            matches!(config(&mut app, "PUT", "database/provider", r#""unknown""#),
            Err(Raised::Problem(problem)) if problem.status == 400)
        );
        assert!(!app.data.measurement.sequence.db_enabled());
        assert!(!blocked.exists());
    }
}
