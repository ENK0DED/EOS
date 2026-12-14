//! `adapter/adapter.py`: ordered providers and the configuration's runtime hooks.

use std::sync::{Arc, PoisonError, RwLock};

use eos_commonsettings::runtime::{self, EnergyManagement};
use eos_config::config::ConfigEos;
use eos_data::{measurement::Measurement, timestamp::now};
use eos_emplan::emplan::plan::get_resources;
use eos_optimization::solution::OptimizationSolution;
use eos_providersettings::adapter::homeassistant::HOMEASSISTANT_ENTITY_ID_PREFIX as PREFIX;
use eos_providersettings::seams::{AdapterProviderIds, HomeAssistantRuntime};
use eos_pydantic::value::{PyErrorValue, Value};
use eos_requests::Transport;
use eos_time::datetime::DateTime;

use crate::{Error, HomeAssistant, Provider, Result, Stage, homeassistant, nodered};

const IDS: [&str; 2] = ["HomeAssistant", "NodeRED"];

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
    fn homeassistant_entity_ids(&self) -> Ids {
        if runtime::current().documentation_mode {
            return Ok(vec![]);
        }
        Ok(
            HomeAssistant::new(self.transport.as_ref(), self.token.as_deref())
                .get_homeassistant_entity_ids()
                .unwrap_or_default(),
        )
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

/// `AdapterContainer` with the two providers of `Adapter`. Exclusive access
/// serializes a complete update. Computed fields only share publication metadata.
pub struct Adapter {
    providers: [Provider; 2],
    token: Option<Arc<str>>,
    shared: Arc<Shared>,
    state: homeassistant::State,
}

impl Adapter {
    /// Use the caller's SUPERVISOR_TOKEN, absent outside an add-on.
    pub fn new(supervisor_token: Option<String>) -> Self {
        Self {
            providers: IDS.map(|id| Provider { id, updated: None }),
            token: supervisor_token.map(Arc::from),
            shared: Arc::default(),
            state: homeassistant::State::default(),
        }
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
                "Unknown provider id: '{id}' of 'dict_keys(['HomeAssistant', 'NodeRED'])'."
            ))
        })
    }

    /// Per-entity errors and warnings from the latest stage. These never abort
    /// acquisition or prevent delivery to other entities.
    pub fn diagnostics(&self) -> &[String] {
        &self.state.diagnostics
    }

    /// Whether the last acquisition registered any new measurement keys.
    pub fn meter_keys_changed(&self) -> bool {
        self.state.meter_keys_changed
    }

    /// Classify each retained diagnostic without inspecting private entity text.
    pub fn diagnostic_is_error(&self, index: usize) -> bool {
        self.state.failures.binary_search(&index).is_ok()
    }

    /// `AdapterContainer.update_data` called by the worker at each adapter stage.
    pub fn update_data(
        &mut self,
        config: &mut ConfigEos,
        measurement: &mut Measurement,
        transport: &dyn Transport,
        stage: Stage<'_>,
        force_enable: bool,
    ) -> Result<()> {
        match stage {
            Stage::DataAcquisition { start, observation } => self.acquire(
                config,
                measurement,
                transport,
                start,
                observation,
                force_enable,
            ),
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
        start: &DateTime,
        observation: &DateTime,
        force_enable: bool,
    ) -> Result<()> {
        self.state.meter_keys_changed = false;
        self.state.diagnostics.clear();
        self.state.failures.clear();
        let [ha, node] = &mut self.providers;
        if force_enable || ha.enabled(config) {
            let client = HomeAssistant::new(transport, self.token.as_deref());
            self.state
                .acquire(&client, config, measurement, start, observation)?;
            ha.updated = Some(now()?);
        }
        if force_enable || node.enabled(config) {
            nodered::update(config, transport, None)?;
            node.updated = Some(now()?);
        }
        Ok(())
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
        self.state.diagnostics.clear();
        self.state.failures.clear();
        let resources = get_resources(plan)
            .map_err(Error::from_core)?
            .into_iter()
            .map(|id| id.str())
            .collect();
        self.set_publication(solution.map(OptimizationSolution::keys), resources);
        let [ha, node] = &self.providers;
        if force_enable || ha.enabled(config) {
            let client = HomeAssistant::new(transport, self.token.as_deref());
            self.state.dispatch(&client, config, plan, solution)?;
        }
        if force_enable || node.enabled(config) {
            nodered::update(config, transport, Some(plan))?;
        }
        Ok(())
    }
}
