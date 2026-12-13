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
pub struct Notifications(mpsc::SyncSender<UrlRequest>);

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
        thread::Builder::new()
            .name("eos-notify".into())
            .spawn(move || {
                let mut failing = false;
                for request in queue {
                    let success = send(&request);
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
        Ok(Self(sender))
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
            .map_err(|_| Error::new("RuntimeError", "Notification queue unavailable"))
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
            .update_reporting(&mut inputs, force_enable, force_update, |_, enabled| {
                let (level, message) = if enabled {
                    (Level::Error, "Selected prediction provider failed")
                } else {
                    (
                        Level::Warning,
                        "Forced update of disabled prediction provider failed",
                    )
                };
                c.log.log(LogRecord::loguru(level, message));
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
        for message in c.adapter.diagnostics() {
            c.log.log(LogRecord::loguru(Level::Warning, message));
        }
        result.map_err(|error| Error::of(&error))
    }

    fn notify(&mut self, url: &str, event: &serde_json::Value) -> Result<()> {
        self.connections.notifications.submit(url, event)
    }
}
