//! `adapter/adapterabc.py`: activation and state across EMS stages.

use eos_config::config::ConfigEos;
use eos_loadfeed::support::{field, list};
use eos_optimization::solution::OptimizationSolution;
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;

/// Inputs of the two stages in which EMS calls AdapterContainer.update_data.
#[derive(Clone, Copy)]
pub enum Stage<'a> {
    /// Acquire measurements and configuration before forecast retrieval.
    DataAcquisition {
        /// Rounded start of the slot, for energy meters.
        start: &'a DateTime,
        /// Actual observation instant, for device readings.
        observation: &'a DateTime,
    },
    /// Publish the active row and instructions of a successful run.
    ControlDispatch {
        /// Validated EnergyManagementPlan.
        plan: &'a Value,
        /// Current published solution, if available.
        solution: Option<&'a OptimizationSolution>,
    },
}

/// `AdapterProvider` metadata retained by the worker.
pub struct Provider {
    pub(crate) id: &'static str,
    pub(crate) updated: Option<DateTime>,
}

impl Provider {
    /// `AdapterProvider.provider_id`.
    pub fn provider_id(&self) -> &'static str {
        self.id
    }

    /// Last completed acquisition, unchanged by dispatch.
    pub fn update_datetime(&self) -> Option<&DateTime> {
        self.updated.as_ref()
    }

    /// `AdapterProvider.enabled` reads the current configuration for every call.
    pub fn enabled(&self, config: &ConfigEos) -> bool {
        let Some(adapter) = config.section("adapter") else {
            return false;
        };
        let selection = field(adapter, "provider");
        selection.as_str_like() == Some(self.id)
            || list(selection)
                .iter()
                .any(|id| id.as_str_like() == Some(self.id))
    }
}

/// Common part of DDBC and FRBC instructions. Other instruction types still
/// produce the two fallback fields of Node-RED.
pub(crate) struct Mode<'a> {
    pub id: &'a str,
    pub factor: &'a Value,
    pub threshold: Option<&'a Value>,
}

pub(crate) fn mode(instruction: &Value) -> Option<Mode<'_>> {
    let kind = field(instruction, "type").as_str_like()?;
    if !matches!(kind, "DDBCInstruction" | "FRBCInstruction") {
        return None;
    }
    let threshold = field(instruction, "peak_shaving_threshold_w");
    Some(Mode {
        id: field(instruction, "operation_mode_id").as_str_like()?,
        factor: field(instruction, "operation_mode_factor"),
        threshold: (kind == "FRBCInstruction" && !matches!(threshold, Value::None))
            .then_some(threshold),
    })
}
