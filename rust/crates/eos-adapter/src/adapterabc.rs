//! `adapter/adapterabc.py`: activation and state across EMS stages.

use std::sync::Arc;

use eos_config::config::ConfigEos;
use eos_data::measurement::Measurement;
use eos_loadfeed::support::{field, list};
use eos_optimization::solution::OptimizationSolution;
use eos_pydantic::value::Value;
use eos_time::datetime::DateTime;

use crate::{Error, Result};

/// Inputs of the two stages in which EMS calls AdapterContainer.update_data.
#[derive(Clone, Copy)]
pub enum Stage<'a> {
    /// Acquire measurements and configuration before forecast retrieval.
    DataAcquisition {
        /// The unrounded time of the run, for all readings.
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

/// Tells whether the server ends the run, also from another thread.
pub type Stop = Arc<dyn Fn() -> bool + Send + Sync>;

/// Called when the acquisition has changed the configuration or stored a reading. The next
/// sensor may take long to answer, and the caller can save what is there.
pub type Progress = Arc<dyn Fn(&mut ConfigEos, &mut Measurement) + Send + Sync>;

/// Class of the error of a stage that the server has ended (`asyncio.CancelledError`).
pub const CANCELLED_ERROR: &str = "CancelledError";

pub(crate) fn check_stop(stop: &Stop) -> Result<()> {
    if stop() {
        return Err(Error::new(CANCELLED_ERROR, "The server is stopping."));
    }
    Ok(())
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
