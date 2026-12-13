//! The outcome of the request layer, everything an optimization run needs: port of
//! `optimization/request/task.py`, with the `ThermalDeviceInfo` of
//! `optimization/request/thermal.py` and the `PlanningWarning` of
//! `optimization/solutionmodel.py`.

use eos_appliance::appliancescheduling::{AppliancePlanInput, ApplianceSettings};
use eos_kernel::PlanningProblem;
use eos_models::thermal::ThermalParams;
use eos_objective::objective::ObjectiveSettings;
use eos_search::settings::{SearchSettings, SearchSpace};

use crate::grid::{Forecasts, TimeGrid};

/// `thermal/thermalmodels.py:ThermalComfortBand`: the comfort band of one slot, as the
/// request built and validated it (minimum <= target <= maximum).
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ComfortBand {
    /// `min_temperature_c`.
    pub min_temperature_c: f64,
    /// `target_temperature_c`.
    pub target_temperature_c: f64,
    /// `max_temperature_c`.
    pub max_temperature_c: f64,
}

/// `request/thermal.py:ThermalDeviceInfo`: a thermal device of the problem with what the
/// solution needs to describe its plan.
#[derive(Debug, Clone)]
pub struct ThermalDeviceInfo {
    /// `source_id`: device id of the heat source.
    pub source_id: String,
    /// `zone_id`: id of the thermal zone it heats.
    pub zone_id: String,
    /// `params`: the device of the planning problem.
    pub params: ThermalParams,
    /// `bands`: comfort band per slot.
    pub bands: Vec<ComfortBand>,
    /// `comfort_eur_per_kh`.
    pub comfort_eur_per_kh: f64,
    /// `protection_eur_per_kh`.
    pub protection_eur_per_kh: f64,
    /// `presence_probability`: forecast probability per slot, possibly missing.
    pub presence_probability: Option<Vec<Option<f64>>>,
    /// `presence_comfort_weight`.
    pub presence_comfort_weight: Option<Vec<f64>>,
}

/// `solutionmodel.py:PlanningWarning`: a part the request left out or adjusted, or a
/// target the plan does not reach.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct PlanningWarning {
    /// `code`: stable identifier of the kind of note.
    pub code: String,
    /// `message`: cause in plain words.
    pub message: String,
    /// `devices`: device ids concerned.
    pub devices: Vec<String>,
}

impl PlanningWarning {
    /// Returns a warning.
    #[must_use]
    pub fn new(code: &str, message: impl Into<String>, devices: Vec<String>) -> Self {
        Self {
            code: code.to_owned(),
            message: message.into(),
            devices,
        }
    }
}

/// The appliance input of a task: [`AppliancePlanInput`] of any settings.
pub type ApplianceInput<'a> = AppliancePlanInput<'a, dyn ApplianceSettings + 'a>;

/// `request/task.py:PlanningTask`: a planning task with its objective, search settings
/// and the names of its devices.
pub type PlanningTask<'a> = Task<ApplianceInput<'a>>;

/// The same task with either borrowed planning inputs or owned appliance runs.
pub struct Task<A> {
    /// `problem`: grid, forecasts, devices, grid connection.
    pub problem: PlanningProblem,
    /// `objective`: weights and targets of the objective.
    pub objective: ObjectiveSettings,
    /// `search`: control levels and effort limits of the search.
    pub search: SearchSettings,
    /// `space`: start slots the appliances may use.
    pub space: SearchSpace,
    /// `grid`: the time grid.
    pub grid: TimeGrid,
    /// `forecasts`: the forecast series as read (slot 0 not reduced).
    pub forecasts: Forecasts,
    /// `battery_ids`, in plan order.
    pub battery_ids: Vec<String>,
    /// `vehicle_ids`.
    pub vehicle_ids: Vec<String>,
    /// `inverter_ids`.
    pub inverter_ids: Vec<String>,
    /// `appliance_ids`.
    pub appliance_ids: Vec<String>,
    /// `appliance_pinned_end_slots`: first slot after the run in progress (0 none).
    pub appliance_pinned_end_slots: Vec<i64>,
    /// `thermal`: the thermal devices with the comfort bands they were built from.
    pub thermal: Vec<ThermalDeviceInfo>,
    /// `appliance_inputs`: empty, or one per appliance.
    pub appliance_inputs: Vec<A>,
    /// `warnings`: parts the request left out or adjusted, copied into the solution.
    pub warnings: Vec<PlanningWarning>,
}
