//! The shared owner of the EOS endpoints and periodic operations.
use crate::lifecycle::{Exit, Settings};
use crate::{
    admin, configrest,
    installation::{Installation, integer, text},
    services::{Connections, Notifications, RunChanges},
    worker::{Probe, Service},
};
use eos_adapter::{Adapter, HomeAssistant};
use eos_commonsettings::runtime::{FixedEnvironment, HostLookup, Runtime};
use eos_config::{
    classes::Sections,
    config::{ConfigEos, Inputs, SystemHost},
};
use eos_data::{DataError, measurement::Measurement};
use eos_ems::{EnergyManagement, Mode, RunOptions};
use eos_http::{
    app::{HandlerResult, Reply},
    eosroutes::RouteRow,
    parity::Pins,
    problem::Raised,
    request::Request,
};
use eos_legacy::Legacy;
use eos_logging::Logger;
use eos_optimization::devices::ResourceRegistry;
use eos_prediction::Prediction;
use eos_presencerest::Profiles;
use eos_pydantic::value::{Dict, PyErrorValue, Value};
use eos_requests::{Fixtures, Network, Transport};
use eos_time::datetime::DateTime;
use std::{io, sync::Arc};
use tokio::sync::watch;

mod publication;

struct Localhost;
impl HostLookup for Localhost {
    fn gethostbyname(&self, name: &str) -> Result<String, PyErrorValue> {
        if name.eq_ignore_ascii_case("localhost") || name.parse::<std::net::Ipv4Addr>().is_ok() {
            Ok(if name.eq_ignore_ascii_case("localhost") {
                "127.0.0.1".into()
            } else {
                name.into()
            })
        } else {
            Err(PyErrorValue {
                class: "gaierror".into(),
                message: "[Errno -2] Name or service not known".into(),
            })
        }
    }
}

pub(crate) struct Application {
    pub(crate) config: ConfigEos,
    pub(crate) data: Installation,
    pub(crate) pins: Option<Pins>,
    pub(crate) log: Arc<Logger>,
    settings: watch::Sender<Settings>,
    published: watch::Sender<publication::Snapshot>,
    stop: watch::Sender<Option<Exit>>,
    started: String,
    profiles: Arc<Profiles>,
    archive: eos_livepv::Archive,
    ems: EnergyManagement,
    connections: Connections,
    legacy: Legacy,
    resources: ResourceRegistry,
}

fn io_error(error: impl std::fmt::Display) -> io::Error {
    io::Error::other(error.to_string())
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
        let adapter = Adapter::new(token.clone());
        let mut sections = Sections::live(&inputs);
        let profiles = Profiles::install(&inputs, &mut sections);
        sections.providers.homeassistant = adapter.runtime(transport.clone());
        sections.providers.adapter_provider_ids = Arc::new(eos_adapter::ProviderIds);
        sections.providers.prediction_provider_ids = Arc::new(eos_prediction::ProviderIds);
        let mut runtime = Runtime::system();
        runtime.ems = Some(adapter.ems_runtime());
        runtime.environment = Arc::new(FixedEnvironment(
            inputs
                .environ
                .iter()
                .map(|(k, v)| (k.clone(), v.into()))
                .collect(),
        ));
        if offline {
            runtime.hosts = Arc::new(Localhost);
        }
        let mut config = ConfigEos::new(
            inputs,
            sections,
            Arc::new(SystemHost),
            runtime,
            &Dict::new(),
        )
        .map_err(io_error)?;
        log.update(&mut config).map_err(io_error)?;
        server_defaults(&mut config)?;
        let mut data = Installation::open(&config, &cwd).map_err(io_error)?;
        let mut ems = EnergyManagement::default();
        ems.package_root = root.into();
        ems.frozen_search = offline;
        ems.cache = data.cache.clone();
        let p = &mut data.prediction;
        eos_liveprices::register(p, (!offline).then(|| transport.clone())).map_err(io_error)?;
        eos_solar::register(p).map_err(io_error)?;
        eos_solar::register_akkudoktor(p, eos_livepv::remote_akkudoktor).map_err(io_error)?;
        let archive = eos_livepv::register(
            p,
            |lat, lon| Ok(eos_solar::sky(lat, lon)?.turbidity),
            move |transport, base, token_override, id| {
                HomeAssistant::new(transport, token.as_deref()).pv_entity(base, token_override, id)
            },
        )
        .map_err(io_error)?;
        eos_presencerest::register(p, ems.presence.clone()).map_err(io_error)?;
        p.check_registration().map_err(io_error)?;
        if offline {
            eos_presencerest::open_fixture_store(&config, &ems.presence).map_err(io_error)?;
        }
        let connections = Connections {
            adapter,
            cache: data.cache.clone(),
            transport,
            log: log.clone(),
            notifications: if offline {
                Notifications::with_sender(log.clone(), |_| false)?
            } else {
                Notifications::start(log.clone())?
            },
            wait: if offline {
                |_| {}
            } else {
                |s| std::thread::sleep(std::time::Duration::from_secs(s))
            },
        };
        settings.send_replace(Settings::read(&config, offline));
        let mut app = Self {
            started,
            config,
            data,
            ems,
            connections,
            settings,
            published: watch::Sender::new(publication::Snapshot::default()),
            stop,
            pins,
            log,
            archive,
            profiles,
            legacy: Legacy::default(),
            resources: ResourceRegistry::default(),
        };
        app.publish(true, true, None);
        Ok(app)
    }

    fn control(&mut self, restart: bool) -> HandlerResult {
        let action = if restart {
            self.data.stores().save().map_err(internal)?;
            Exit::Restart {
                data: text(&self.config, "general/data_folder_path"),
                config: text(&self.config, "general/config_folder_path"),
            }
        } else {
            Exit::Stop
        };
        self.stop.send_replace(Some(action));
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
    }

    fn dispatch(
        &mut self,
        row: &'static RouteRow,
        request: Request,
        changes: &mut RunChanges,
    ) -> HandlerResult {
        let path = row.1;
        if path.starts_with("/v1/admin/") {
            return match row.2 {
                "fastapi_admin_server_restart_post" => self.control(true),
                "fastapi_admin_server_shutdown_post" => self.control(false),
                name => self.data.stores().handle(name),
            };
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
                database: &self.data.database,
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
            && row.0 == "POST"
            && matches!(
                path,
                "/v1/energy-management/run" | "/v1/optimize" | "/optimize"
            )
        {
            self.log.ems_error(ems.stage().as_str());
        }
        result
    }

    pub(crate) fn scheduled_run(&mut self, changes: &mut RunChanges) -> eos_ems::Result<()> {
        let mut run = changes.track(&mut self.data.prediction, &mut self.connections);
        let mut services = eos_emsrest::with_legacy(&mut run, &mut self.legacy);
        self.ems
            .run_mut(
                &mut self.config,
                &mut self.data.measurement,
                &mut services,
                &RunOptions::default(),
            )
            .map(drop)
            .inspect_err(|_| self.log.ems_error(self.ems.stage().as_str()))
    }

    pub(crate) fn finish(
        &mut self,
        generation: u64,
        changes: RunChanges,
        response: Option<(&RouteRow, &HandlerResult)>,
    ) -> io::Result<()> {
        let settings_changed = self.config.settings_generation() != generation;
        let result = self.refresh(settings_changed);
        // Computed settings also depend on device profiles, adapter readings
        // and solution columns. Even a failed run may have acquired readings.
        let config_response = response.is_some_and(|(row, reply)| {
            reply.is_ok()
                && row.0 != "GET"
                && (row.1.starts_with("/v1/config") || row.1.starts_with("/v1/profile/"))
        });
        self.publish(
            settings_changed || changes.adapter_settings || changes.published || config_response,
            changes.published,
            response,
        );
        if let Some((url, event)) = changes.notification
            && self.connections.notifications.submit(&url, &event).is_err()
        {
            use eos_http::log::{Level, LogRecord};
            self.connections.log.log(LogRecord::loguru(
                Level::Warning,
                "Optimization notification queue unavailable",
            ));
        }
        result
    }

    fn refresh(&mut self, settings_changed: bool) -> io::Result<()> {
        if !self.ems.log.is_empty() {
            self.log.ems_diagnostics(&self.ems.log);
            self.ems.log.clear();
        }
        if settings_changed {
            self.log.refresh(&self.config).map_err(io_error)?;
            self.settings
                .send_replace(Settings::read(&self.config, self.pins.is_some()));
        }
        self.data.refresh(&self.config).map_err(io_error)?;
        Ok(())
    }
}

impl Service for Application {
    fn health(&self) -> Probe {
        let settings = self.settings.subscribe();
        let published = self.published.subscribe();
        admin::probe_with_completion(
            self.ems.run_times(),
            self.started.clone(),
            crate::startup::EOS_VERSION.into(),
            self.pins.clone(),
            move || settings.borrow().slot_seconds,
            move || published.borrow().completed.clone(),
        )
    }
    fn probes(&self) -> Vec<(&'static str, Probe)> {
        self.published.borrow().probes(&self.published)
    }
    fn handle(&mut self, row: &'static RouteRow, request: Request) -> HandlerResult {
        let context = self.pins.as_ref().map(Pins::context).unwrap_or_default();
        eos_time::context::with_context(context, || {
            let generation = self.config.settings_generation();
            let mut changes = RunChanges::default();
            let reply = self.dispatch(row, request, &mut changes);
            self.finish(generation, changes, Some((row, &reply)))
                .map_err(internal)?;
            reply
        })
    }
}

struct Forecast<'a> {
    ems: &'a mut EnergyManagement,
    changes: &'a mut RunChanges,
    connections: &'a mut Connections,
    database: &'a eos_data::store::DatabaseStore,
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
            .map_err(|error| DataError::runtime(error.to_string()))
    }
    fn refresh_measurement(&mut self, c: &ConfigEos, m: &mut Measurement) -> eos_data::Result<()> {
        eos_measurementrest::refresh(
            c,
            m,
            self.database.sequence_settings(text(c, "general/timezone")),
        )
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
        let generation = app.config.settings_generation();
        app.config
            .set_nested_value("optimization/interval_sec", &Value::from(900))
            .unwrap();
        app.finish(generation, RunChanges::default(), None).unwrap();
        let slot = app.ems.ensure_start_datetime(&app.config).unwrap();
        assert_eq!(
            slot.int_timestamp().unwrap(),
            instant_us("2026-09-16T08:15:00Z").unwrap() / 1_000_000
        );
    });
}

#[cfg(test)]
mod tests;
