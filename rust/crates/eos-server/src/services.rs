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
    /// Report adapter warnings to the same sink as HTTP and lifecycle messages.
    pub log: Arc<dyn LogSink>,
    /// Submit an optimization notification without blocking a planning run.
    pub notifications: Notifications,
    /// Inter-request retry delay in seconds.
    pub wait: fn(u64),
}

/// A single bounded sender keeps a slow notification target off the planning worker.
pub struct Notifications(
    mpsc::SyncSender<UrlRequest>,
    pub(crate) crate::monitor::Monitor,
);

impl Notifications {
    /// Send optimization events using the reference five-second timeout.
    ///
    /// # Errors
    ///
    /// Returns an error if the notification thread cannot be started.
    pub fn start(log: Arc<dyn LogSink>) -> std::io::Result<Self> {
        Self::with_sender(log, |request| {
            urlopen(request, Some(Seconds::Float(5.0))).is_ok()
        })
    }

    /// Supply the sender explicitly for an offline installation.
    ///
    /// # Errors
    ///
    /// Returns an error if the notification thread cannot be started.
    pub fn with_sender(
        log: Arc<dyn LogSink>,
        send: impl Fn(&UrlRequest) -> bool + Send + 'static,
    ) -> std::io::Result<Self> {
        let (sender, queue) = mpsc::sync_channel(32);
        let monitor = crate::monitor::Monitor::default();
        let observer = monitor.clone();
        thread::Builder::new()
            .name("eos-notify".into())
            .spawn(move || {
                let mut failing = false;
                for request in queue {
                    let success = send(&request);
                    if success {
                        observer.set(
                            "last_notification_at",
                            serde_json::json!(crate::admin::timestamp(None).ok()),
                        );
                    } else {
                        observer.increment("missed_notifications");
                    }
                    if success == failing {
                        let (level, message) = if success {
                            (Level::Info, "Optimization notification works again.")
                        } else {
                            (Level::Warning, "Optimization notification failed.")
                        };
                        log.log(LogRecord::loguru(level, message));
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
    /// Active prediction container including provider state and stores.
    pub prediction: &'a mut Prediction,
    /// The installation's connections.
    pub connections: &'a mut Connections,
}

impl Services for Run<'_> {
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
        inputs.wait = &c.wait;
        self.prediction
            .update_reporting(&mut inputs, force_enable, force_update, |id, enabled| {
                c.log.provider_failure(id, enabled);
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
        start: &DateTime,
        observation: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        published: Option<&Published>,
    ) -> Result<()> {
        let c = &mut self.connections;
        let transport = c.transport.as_ref();
        let result = match (stage, published) {
            (Stage::DataAcquisition, _) => c.adapter.acquire(
                config,
                measurement,
                transport,
                start,
                observation,
                force_enable,
            ),
            (Stage::ControlDispatch, Some(plan)) => c.adapter.dispatch(
                config,
                transport,
                &plan.energy_management_plan,
                Some(&plan.optimization_solution),
                force_enable,
            ),
            _ => return Ok(()),
        };
        if force_enable || !c.adapter.enabled_providers(config).is_empty() {
            let monitor = &c.notifications.1;
            let failures = (0..c.adapter.diagnostics().len())
                .filter(|&i| c.adapter.diagnostic_is_error(i))
                .count();
            let dispatch = stage == Stage::ControlDispatch;
            monitor.set(
                if dispatch {
                    "dispatch_errors"
                } else {
                    "mapping_errors"
                },
                serde_json::json!(failures + usize::from(result.is_err())),
            );
            if failures == 0 && result.is_ok() {
                monitor.set(
                    if dispatch {
                        "last_dispatch_at"
                    } else {
                        "last_acquisition_at"
                    },
                    serde_json::json!(crate::admin::timestamp(None).ok()),
                );
            }
        }
        for index in 0..c.adapter.diagnostics().len() {
            let (level, summary) = if c.adapter.diagnostic_is_error(index) {
                (Level::Error, "Home Assistant entity update failed")
            } else {
                (Level::Warning, "Legacy Home Assistant measurement key")
            };
            c.log.log(LogRecord::loguru(level, summary));
        }
        result.map_err(|error| Error::of(&error))
    }

    fn notify(&mut self, url: &str, event: &serde_json::Value) -> Result<()> {
        self.connections.notifications.submit(url, event)
    }
}

/// Collected on the worker for one operation. An EMS run can change computed
/// settings without advancing the configuration generation. Its completion
/// notification must wait until the HTTP readers see the corresponding plan.
#[derive(Default)]
pub(crate) struct RunChanges {
    pub adapter_settings: bool,
    pub published: bool,
    pub notification: Option<(String, serde_json::Value)>,
}

impl RunChanges {
    pub(crate) fn track<'a>(
        &'a mut self,
        prediction: &'a mut Prediction,
        connections: &'a mut Connections,
    ) -> impl Services + 'a {
        ManagedRun {
            run: Run {
                prediction,
                connections,
            },
            changes: self,
        }
    }
}

struct ManagedRun<'a> {
    run: Run<'a>,
    changes: &'a mut RunChanges,
}

impl Services for ManagedRun<'_> {
    fn update_prediction_with_config(
        &mut self,
        config: &ConfigEos,
        start: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        force_update: bool,
    ) -> Result<()> {
        self.run.update_prediction_with_config(
            config,
            start,
            measurement,
            force_enable,
            force_update,
        )
    }

    fn raw_series_with_config(
        &mut self,
        config: &ConfigEos,
        key: &str,
    ) -> Result<Option<RawSeries>> {
        self.run.raw_series_with_config(config, key)
    }

    fn adapter_mut(
        &mut self,
        config: &mut ConfigEos,
        stage: Stage,
        start: &DateTime,
        observation: &DateTime,
        measurement: &mut Measurement,
        force_enable: bool,
        published: Option<&Published>,
    ) -> Result<()> {
        // Dispatch follows a successful publication even if delivery fails.
        // Clocks and solution IDs can repeat, notably during offline replay.
        // Home Assistant can assign meter keys directly, without a settings
        // generation change. A provider-only forecast pass needs no refresh.
        self.changes.adapter_settings |= stage == Stage::DataAcquisition
            && (force_enable
                || !self
                    .run
                    .connections
                    .adapter
                    .enabled_providers(config)
                    .is_empty());
        self.changes.published |= stage == Stage::ControlDispatch && published.is_some();
        self.run.adapter_mut(
            config,
            stage,
            start,
            observation,
            measurement,
            force_enable,
            published,
        )
    }

    fn notify(&mut self, url: &str, event: &serde_json::Value) -> Result<()> {
        self.changes.notification = Some((url.to_owned(), event.clone()));
        Ok(())
    }
}
