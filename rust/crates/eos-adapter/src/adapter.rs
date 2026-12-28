//! `adapter/adapter.py`: ordered providers and the configuration's runtime hooks.

use std::sync::{Arc, PoisonError, RwLock};
use std::time::Instant;

use eos_commonsettings::runtime::{self, EnergyManagement};
use eos_config::config::ConfigEos;
use eos_data::{measurement::Measurement, timestamp::now};
use eos_emplan::emplan::plan::get_resources;
use eos_mqtt::Connect;
use eos_optimization::solution::OptimizationSolution;
use eos_providersettings::adapter::homeassistant::HOMEASSISTANT_ENTITY_ID_PREFIX as PREFIX;
use eos_providersettings::seams::{AdapterProviderIds, HomeAssistantRuntime};
use eos_pydantic::value::{PyErrorValue, Value};
use eos_requests::Transport;
use eos_time::datetime::DateTime;

use crate::adapterabc::{Progress, Stop, check_stop};
use crate::diagnostics::{Diagnostic, Diagnostics, Kind};
use crate::homeassistant::{EntityIds, UNREACHABLE};
use crate::mqtt::Log;
use crate::{Error, HomeAssistant, Provider, Result, Stage, homeassistant, mqtt, nodered};

const IDS: [&str; 3] = ["HomeAssistant", "NodeRED", "MQTT"];

/// `adapter_providers()` for the settings validators, available before EMS starts.
pub struct ProviderIds;
impl AdapterProviderIds for ProviderIds {
    fn adapter_provider_ids(&self) -> Vec<String> {
        IDS.map(str::to_owned).into()
    }
}

#[derive(Default)]
struct Publication {
    columns: Option<Vec<String>>,
    resources: Vec<String>,
}

#[derive(Default)]
struct Shared(RwLock<Publication>);
impl EnergyManagement for Shared {
    fn optimization_solution_columns(
        &self,
    ) -> std::result::Result<Option<Vec<String>>, PyErrorValue> {
        Ok(self
            .0
            .read()
            .unwrap_or_else(PoisonError::into_inner)
            .columns
            .clone())
    }
}

struct Runtime {
    transport: Arc<dyn Transport + Send + Sync>,
    token: Option<Arc<str>>,
    shared: Arc<Shared>,
    entity_ids: EntityIds,
}

fn entity_ids(mut names: Vec<String>) -> Vec<String> {
    names.sort();
    names.dedup();
    names
        .into_iter()
        .map(|name| format!("{PREFIX}{name}"))
        .collect()
}

type Ids = std::result::Result<Vec<String>, PyErrorValue>;

impl HomeAssistantRuntime for Runtime {
    fn homeassistant_entity_ids(&self, base_url: Option<&str>, token: Option<&str>) -> Ids {
        if runtime::current().documentation_mode {
            return Ok(vec![]);
        }
        Ok(self.entity_ids.get(Instant::now, || {
            HomeAssistant::new(self.transport.as_ref(), self.token.as_deref())
                .with_access(base_url, token)
                .get_homeassistant_entity_ids()
        }))
    }

    fn eos_solution_entity_ids(&self) -> Ids {
        if runtime::current().documentation_mode {
            return Ok(vec![]);
        }
        Ok(entity_ids(
            self.shared
                .optimization_solution_columns()?
                .unwrap_or_default(),
        ))
    }

    fn eos_device_instruction_entity_ids(&self) -> Ids {
        if runtime::current().documentation_mode {
            return Ok(vec![]);
        }
        let state = self.shared.0.read().unwrap_or_else(PoisonError::into_inner);
        Ok(entity_ids(state.resources.clone()))
    }
}

/// `AdapterContainer` with the three providers of `Adapter`. Exclusive access
/// serializes a complete update. Computed fields only share publication metadata.
pub struct Adapter {
    providers: [Provider; 3],
    token: Option<Arc<str>>,
    shared: Arc<Shared>,
    homeassistant: homeassistant::State,
    mqtt: mqtt::State,
    connector: Arc<dyn Connect>,
    log: Log,
    stop: Stop,
    progress: Progress,
    notes: Diagnostics,
}

impl Adapter {
    /// Use the caller's SUPERVISOR_TOKEN, absent outside an add-on. MQTT connects through
    /// `connector` and tells `log` about its connection.
    pub fn new(supervisor_token: Option<String>, connector: Arc<dyn Connect>, log: Log) -> Self {
        Self {
            providers: IDS.map(|id| Provider { id, updated: None }),
            token: supervisor_token.map(Arc::from),
            shared: Arc::default(),
            homeassistant: homeassistant::State::default(),
            mqtt: mqtt::State::default(),
            connector,
            log,
            stop: Arc::new(|| false),
            progress: Arc::new(|_, _| {}),
            notes: Diagnostics::default(),
        }
    }

    /// Ask `stop` before each adapter and each MQTT entity. The stage then fails with
    /// [`crate::CANCELLED_ERROR`] and the rest is not delivered.
    #[must_use]
    pub fn stopped_by(mut self, stop: Stop) -> Self {
        self.stop = stop;
        self
    }

    /// Call `progress` after each change of the acquisition.
    #[must_use]
    pub fn reporting(mut self, progress: Progress) -> Self {
        self.progress = progress;
        self
    }

    /// Close the connection to the MQTT broker before the server ends, so that the broker
    /// shows EOS as offline at once. A later dispatch would connect again.
    pub fn close(&mut self) {
        self.mqtt.stop();
    }

    /// Service for the three HomeAssistantAdapterCommonSettings computed fields.
    pub fn runtime(
        &self,
        transport: Arc<dyn Transport + Send + Sync>,
    ) -> Arc<dyn HomeAssistantRuntime> {
        Arc::new(Runtime {
            transport,
            token: self.token.clone(),
            shared: self.shared.clone(),
            entity_ids: EntityIds::default(),
        })
    }

    /// Service for OptimizationCommonSettings.keys using the same publication.
    pub fn ems_runtime(&self) -> Arc<dyn EnergyManagement> {
        self.shared.clone()
    }

    /// Set the published column and resource names independently of delivery.
    /// Used also when restoring an existing publication.
    pub fn set_publication(&mut self, columns: Option<Vec<String>>, resources: Vec<String>) {
        *self
            .shared
            .0
            .write()
            .unwrap_or_else(PoisonError::into_inner) = Publication { columns, resources };
    }

    /// `AdapterContainer.enabled_providers`, in registration order.
    pub fn enabled_providers(&self, config: &ConfigEos) -> Vec<&Provider> {
        self.providers
            .iter()
            .filter(|p| p.enabled(config))
            .collect()
    }

    /// `AdapterContainer.provider_by_id`, including disabled providers.
    pub fn provider_by_id(&self, id: &str) -> Result<&Provider> {
        self.providers.iter().find(|p| p.id == id).ok_or_else(|| {
            Error::value(format!(
                "Unknown provider id: '{id}' of 'dict_keys(['HomeAssistant', 'NodeRED', 'MQTT'])'."
            ))
        })
    }

    /// Errors and warnings of the latest stage that did not end it, e.g. of single
    /// entities.
    pub fn diagnostics(&self) -> &[Diagnostic] {
        self.notes.all()
    }

    /// Whether the last acquisition registered any new measurement keys.
    pub fn meter_keys_changed(&self) -> bool {
        self.homeassistant.meter_keys_changed
    }

    /// `AdapterContainer.update_data` called by the worker at each adapter stage. A failing
    /// adapter does not stop the others: they are updated first, then the failures are
    /// raised together.
    pub fn update_data(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        transport: &dyn Transport,
        stage: Stage<'_>,
        force_enable: bool,
    ) -> Result<()> {
        match stage {
            Stage::DataAcquisition { observation } => {
                self.acquire(config, measurement, transport, observation, force_enable)
            }
            Stage::ControlDispatch { plan, solution } => {
                self.dispatch(config, transport, plan, solution, force_enable)
            }
        }
    }

    /// Refresh the settings and measurements before prediction, in provider order.
    pub fn acquire(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        transport: &dyn Transport,
        observation: &DateTime,
        force_enable: bool,
    ) -> Result<()> {
        self.homeassistant.meter_keys_changed = false;
        self.notes.clear();
        let mut failures = Vec::new();
        let [ha, node, mqtt] = &mut self.providers;
        if force_enable || ha.enabled(config) {
            let (base_url, token) = homeassistant::access(config);
            let client = HomeAssistant::new(transport, self.token.as_deref())
                .with_access(base_url.as_deref(), token.as_deref());
            let outcome = self.homeassistant.acquire(
                &client,
                config,
                measurement,
                observation,
                &self.progress,
                &mut self.notes,
            );
            match reached(outcome, "DATA_AQUISITION", &mut self.notes) {
                Ok(true) => ha.updated = Some(now()?),
                // The update time stays unchanged.
                Ok(false) => {}
                Err(error) => failures.push(failure(ha, &error)),
            }
        }
        check_stop(&self.stop)?;
        if force_enable || node.enabled(config) {
            match nodered::update(config, transport, None) {
                Ok(()) => node.updated = Some(now()?),
                Err(error) => failures.push(failure(node, &error)),
            }
        }
        if !force_enable && !mqtt.enabled(config) {
            self.mqtt.stop();
        }
        raise(failures)
    }

    /// Send active controls after publication. This stage only needs read access
    /// to settings. An HTTP failure leaves the published metadata available.
    pub fn dispatch(
        &mut self,
        config: &ConfigEos,
        transport: &dyn Transport,
        plan: &Value,
        solution: Option<&OptimizationSolution>,
        force_enable: bool,
    ) -> Result<()> {
        self.notes.clear();
        let resources = match plan {
            Value::None => vec![],
            plan => get_resources(plan).map_err(Error::from_core)?,
        };
        let resources = resources.into_iter().map(|id| id.str()).collect();
        self.set_publication(solution.map(OptimizationSolution::keys), resources);
        let mut failures = Vec::new();
        let [ha, node, mqtt] = &self.providers;
        if force_enable || ha.enabled(config) {
            let (base_url, token) = homeassistant::access(config);
            let client = HomeAssistant::new(transport, self.token.as_deref())
                .with_access(base_url.as_deref(), token.as_deref());
            let by_mqtt = self.mqtt.publishes_to_homeassistant(
                config,
                mqtt.enabled(config),
                self.token.as_deref(),
            );
            let outcome = self.homeassistant.dispatch(
                &client,
                config,
                plan,
                solution,
                &by_mqtt,
                &mut self.notes,
            );
            if let Err(error) = reached(outcome, "CONTROL_DISPATCH", &mut self.notes) {
                failures.push(failure(ha, &error));
            }
        }
        check_stop(&self.stop)?;
        if (force_enable || node.enabled(config))
            && let Err(error) = nodered::update(config, transport, Some(plan))
        {
            failures.push(failure(node, &error));
        }
        check_stop(&self.stop)?;
        if force_enable || mqtt.enabled(config) {
            let network = mqtt::Network {
                connector: &self.connector,
                transport,
                supervisor_token: self.token.as_deref(),
                log: &self.log,
                stop: &self.stop,
            };
            if let Err(error) =
                self.mqtt
                    .dispatch(&network, config, plan, solution, &mut self.notes)
            {
                failures.push(failure(mqtt, &error));
            }
        } else {
            self.mqtt.stop();
        }
        raise(failures)
    }
}

/// Whether Home Assistant was reached. If not, one message stands for the requests of the
/// stage that were not sent, and the adapter does not fail.
fn reached(outcome: Result<()>, stage: &str, notes: &mut Diagnostics) -> Result<bool> {
    match outcome {
        Ok(()) => Ok(true),
        Err(error) if error.class == UNREACHABLE => {
            notes.add(
                Kind::Unreachable,
                &format!("{error}: remaining requests of stage {stage} are skipped."),
            );
            Ok(false)
        }
        Err(error) => Err(error),
    }
}

/// The message about a failed adapter. The reference puts the traceback of Python after it.
fn failure(provider: &Provider, error: &Error) -> String {
    format!("Adapter {} fails on update:\n{error}\n", provider.id)
}

fn raise(failures: Vec<String>) -> Result<()> {
    if failures.is_empty() {
        Ok(())
    } else {
        Err(Error::runtime(failures.join("\n")))
    }
}
