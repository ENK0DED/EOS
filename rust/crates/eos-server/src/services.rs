//! Connect a planning run to the same forecasts, sensors and adapters used by REST.

use eos_adapter::Adapter;
use eos_cache::coreabc::Registry;
use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_ems::{Error, Published, Result, Services, Stage};
use eos_http::log::{Level, LogRecord, LogSink};
use eos_optimization::forecast::{RawSeries, from_series};
use eos_prediction::{Inputs, Prediction};
use eos_requests::{Seconds, Transport, UrlRequest, urlopen};
use eos_time::datetime::DateTime;
use std::sync::{Arc, mpsc};
use std::thread;

/// The external services of a single installation. Use an offline transport and
/// a recording notification callback when replaying an installation.
pub struct Connections {
    /// Adapter selection and last successful updates, retained across runs.
    pub adapter: Adapter,
    /// Shared request/forecast cache.
    pub cache: Arc<Registry>,
    /// Outgoing provider and adapter traffic.
    pub transport: Arc<dyn Transport + Send + Sync>,
    /// The sink of the HTTP and lifecycle messages.
    pub log: Arc<dyn LogSink>,
    /// Submit an optimization notification without blocking a planning run.
    pub notifications: Notifications,
    /// Shared runtime observations, independent of the notification transport.
    pub monitor: crate::monitor::Monitor,
    /// Inter-request retry delay in seconds.
    pub wait: fn(u64),
}

/// Sends no request any more for an operation that the server has ended, and gives it no
/// late answer.
pub(crate) struct Stoppable {
    pub(crate) transport: Arc<dyn Transport + Send + Sync>,
    pub(crate) monitor: crate::monitor::Monitor,
}

impl Transport for Stoppable {
    fn check_environment(&self) -> eos_requests::Result<()> {
        self.transport.check_environment()
    }

    fn check_answer(&self) -> eos_requests::Result<()> {
        if self.monitor.cancelled() {
            return Err(eos_requests::Error::new(
                eos_requests::Class::ConnectionError,
                "The server is stopping.",
            ));
        }
        self.transport.check_answer()
    }

    fn send(
        &self,
        pools: &mut eos_requests::Pools,
        request: &eos_requests::PreparedRequest,
        timeout: &eos_requests::Timeout,
    ) -> eos_requests::Result<eos_requests::Reply> {
        self.check_answer()?;
        self.transport.send(pools, request, timeout)
    }

    fn websocket(
        &self,
        url: &str,
        deadline: std::time::Instant,
    ) -> eos_requests::Result<eos_requests::WebSocket> {
        self.check_answer()?;
        self.transport.websocket(url, deadline)
    }
}

/// The messages of the MQTT adapter about its connection.
#[must_use]
pub fn broker_log() -> eos_adapter::Log {
    Arc::new(|severity, text: &str| {
        let level = match severity {
            eos_adapter::Severity::Info => eos_log::Level::Info,
            eos_adapter::Severity::Warning => eos_log::Level::Warning,
            eos_adapter::Severity::Error => eos_log::Level::Error,
        };
        eos_log::log(level, "adapter.mqtt", format_args!("{text}"));
    })
}

/// A single bounded sender keeps a slow notification target off the planning worker.
pub struct Notifications(mpsc::SyncSender<UrlRequest>, crate::monitor::Monitor);

impl Notifications {
    /// Send optimization events using the reference five-second timeout.
    ///
    /// # Errors
    ///
    /// Returns an error if the notification thread cannot be started.
    pub fn start(log: Arc<dyn LogSink>, monitor: crate::monitor::Monitor) -> std::io::Result<Self> {
        Self::with_sender(log, monitor, |request| {
            urlopen(request, Some(Seconds::Float(5.0)))
                .map(drop)
                .map_err(|error| error.to_string())
        })
    }

    /// Supply the sender explicitly for an offline installation. Its error is the text of the
    /// message.
    ///
    /// # Errors
    ///
    /// Returns an error if the notification thread cannot be started.
    pub fn with_sender(
        log: Arc<dyn LogSink>,
        monitor: crate::monitor::Monitor,
        send: impl Fn(&UrlRequest) -> std::result::Result<(), String> + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, queue) = mpsc::sync_channel(32);
        let observer = monitor.clone();
        thread::Builder::new()
            .name("eos-notify".into())
            .spawn(move || {
                let mut failing = false;
                for request in queue {
                    let sent = send(&request);
                    let success = sent.is_ok();
                    if success {
                        observer.set(
                            "last_notification_at",
                            serde_json::json!(crate::admin::timestamp(None).ok()),
                        );
                    } else {
                        observer.increment("missed_notifications");
                    }
                    if success == failing {
                        let subject = format!("Optimization notification to {}", request.url);
                        let (level, message) = match sent {
                            Ok(()) => (Level::Info, format!("{subject} works again.")),
                            Err(error) => (Level::Warning, format!("{subject} failed: {error}")),
                        };
                        log.log(LogRecord::loguru(level, &message));
                    }
                    failing = !success;
                }
            })?;
        Ok(Self(sender, monitor))
    }

    /// Queue a completion event as JSON. Fails if the queue cannot accept it.
    pub fn submit(&self, url: &str, event: &serde_json::Value) -> Result<()> {
        let data =
            serde_json::to_vec(event).map_err(|e| Error::new("ValueError", e.to_string()))?;
        self.0
            .try_send(UrlRequest {
                url: url.into(),
                method: Some("POST".into()),
                headers: vec![("Content-Type".into(), "application/json".into())],
                data: Some(data),
            })
            .map_err(|_| {
                self.1.increment("missed_notifications");
                Error::new("RuntimeError", "Notification queue unavailable")
            })
    }
}

/// Short-lived borrow for a scheduled run, a forecast refresh or a user request.
pub struct Run<'a> {
    changes: &'a mut RunChanges,
    /// Active prediction container including provider state and stores.
    pub prediction: &'a mut Prediction,
    /// The installation's connections.
    pub connections: &'a mut Connections,
}

/// Drops the messages of an operation that the server has ended: a provider whose requests
/// are refused then did not fail.
struct Quiet {
    sink: eos_log::SharedSink,
    monitor: crate::monitor::Monitor,
}

impl eos_log::Sink for Quiet {
    fn enabled(&self, level: eos_log::Level) -> bool {
        !self.monitor.cancelled() && self.sink.enabled(level)
    }

    fn write(&self, record: &eos_log::Record<'_>) {
        self.sink.write(record);
    }
}

fn quiet_when_cancelled<R>(monitor: &crate::monitor::Monitor, update: impl FnOnce() -> R) -> R {
    let sink = eos_log::current().map(|sink| {
        Arc::new(Quiet {
            sink,
            monitor: monitor.clone(),
        }) as eos_log::SharedSink
    });
    eos_log::with_sink(sink, update)
}

/// The delay between two attempts of a provider, none after the server has ended the run.
fn retry_delay(connections: &Connections) -> impl Fn(u64) + '_ {
    |seconds| {
        if !connections.monitor.cancelled() {
            (connections.wait)(seconds);
        }
    }
}

impl Services for Run<'_> {
    fn stop(&self) -> Option<eos_ems::Stop> {
        let monitor = self.connections.monitor.clone();
        Some(Arc::new(move || monitor.cancelled()))
    }

    fn update_provider(
        &mut self,
        config: &ConfigEos,
        id: &str,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        let c = &self.connections;
        let mut inputs = Inputs::new(
            config,
            measurement,
            Some(start),
            &c.cache,
            c.transport.as_ref(),
        );
        let wait = retry_delay(c);
        inputs.wait = &wait;
        let prediction = &mut self.prediction;
        quiet_when_cancelled(&c.monitor, || {
            prediction.update_provider(id, &mut inputs, force_enable, force_update)
        })
        .map_err(|error| Error::of(&error))
    }

    fn update_prediction_with_config(
        &mut self,
        config: &ConfigEos,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        let c = &self.connections;
        let mut inputs = Inputs::new(
            config,
            measurement,
            Some(start),
            &c.cache,
            c.transport.as_ref(),
        );
        let wait = retry_delay(c);
        inputs.wait = &wait;
        let prediction = &mut self.prediction;
        quiet_when_cancelled(&c.monitor, || {
            prediction.update_data(&mut inputs, force_enable, force_update)
        })
        .map_err(|error| Error::of(&error))
    }

    fn raw_series_with_config(
        &mut self,
        config: &ConfigEos,
        key: &str,
    ) -> Result<Option<RawSeries>> {
        from_series(
            self.prediction
                .key_to_raw_series(config, key, None, None, false),
        )
    }

    fn adapter_mut(
        &mut self,
        config: &mut ConfigEos,
        stage: Stage,
        _: &DateTime,
        observation: &DateTime,
        measurement: &mut Measurement,
        published: Option<&Published>,
    ) -> Result<()> {
        let c = &mut self.connections;
        // Acquisition can assign meter keys even on a later failure.
        let enabled = !c.adapter.enabled_providers(config).is_empty();
        let generation = config.settings_generation();
        let transport = c.transport.as_ref();
        let result = match (stage, published) {
            (Stage::DataAcquisition, _) => {
                c.adapter
                    .acquire(config, measurement, transport, observation, false)
            }
            (Stage::ControlDispatch, Some(plan)) => c.adapter.dispatch(
                config,
                transport,
                &plan.energy_management_plan,
                Some(&plan.optimization_solution),
                false,
            ),
            _ => return Ok(()),
        };
        if stage == Stage::DataAcquisition {
            self.changes.adapter_settings |=
                c.adapter.meter_keys_changed() || generation != config.settings_generation();
            // The run goes on to the network. What was read just now can be saved meanwhile.
            c.monitor.checkpoint.refresh(config, measurement);
        }
        let failed = |note: &eos_adapter::Diagnostic| note.kind.is_error();
        if c.monitor.cancelled() && (result.is_err() || c.adapter.diagnostics().iter().any(failed))
        {
            // Refused by `Stoppable` or not sent at all. That is no failure of an adapter.
            return Err(Error::new(
                eos_ems::CANCELLED_ERROR,
                "The server is stopping.",
            ));
        }
        if enabled {
            let failures = c.adapter.diagnostics().iter();
            let failures = failures.filter(|note| note.kind.is_error()).count();
            let errors = failures + usize::from(result.is_err());
            if stage == Stage::ControlDispatch {
                self.changes.delivery_errors = Some(errors);
            } else {
                c.monitor.acquisition(errors);
            }
        }
        for note in c.adapter.diagnostics() {
            let level = if note.kind.is_error() {
                eos_log::Level::Error
            } else {
                eos_log::Level::Warning
            };
            eos_log::log(level, note.kind.module(), format_args!("{}", note.message));
        }
        result.map_err(|error| Error::of(&error))
    }

    fn plan_committed(&mut self) {
        self.changes.published = true;
    }

    fn notify(&mut self, url: &str, event: &serde_json::Value) -> Result<()> {
        self.changes.notification = Some((url.to_owned(), event.clone()));
        Ok(())
    }
}

/// Collected on the worker for one operation. An EMS run can change computed
/// settings without advancing the configuration generation. Its completion
/// notification must wait until the HTTP readers see the corresponding plan.
#[derive(Default)]
pub struct RunChanges {
    pub(crate) adapter_settings: bool,
    pub(crate) delivery_errors: Option<usize>,
    pub(crate) published: bool,
    pub(crate) notification: Option<(String, serde_json::Value)>,
}

impl RunChanges {
    /// Collect effects even if a later stage fails.
    pub fn track<'a>(
        &'a mut self,
        prediction: &'a mut Prediction,
        connections: &'a mut Connections,
    ) -> Run<'a> {
        Run {
            prediction,
            connections,
            changes: self,
        }
    }
}
