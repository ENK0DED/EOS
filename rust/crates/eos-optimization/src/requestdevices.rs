//! The electrical devices of a planning request: the `ElectricDevices` of
//! `optimization/request/devices.py`.
//!
//! The `DeviceResolver` that fills it from the configuration and the measurements is not
//! ported: it reads the device settings models (dates, time windows) and the measurement
//! store. The planning request takes the resolved devices as an input.
//
// WAITING (eos-data): `DeviceResolver.resolve` reads the state of charge, the full charge
// history and the appliance reports from the measurement store.
// WAITING (eos-devsettings date/timewindow fields): the vehicle deadlines, the reserve
// windows and the appliance settings are date and time window fields of the device
// settings models.

use eos_models::appliance::ApplianceParams;
use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_objective::objective::{FullChargeTarget, VehicleTarget};
use eos_objective::reserve::ReserveTargets;

use crate::task::{ApplianceInput, PlanningWarning};

/// The fields of `devices/settings/batterysettings.py:BatteriesCommonSettings` the search
/// settings are built from (`PlanningRequest._search`), as the validated model holds them.
#[derive(Debug, Clone, PartialEq)]
pub struct BatterySearchSettings {
    /// `discharge_rates`: discharge ceilings, ascending and in (0, 1]; `None` or empty for
    /// on/off discharging.
    pub discharge_rates: Option<Vec<f64>>,
    /// `adapter_supports_discharge_limit`.
    pub adapter_supports_discharge_limit: bool,
    /// `grid_export_rates`: export levels, ascending and in (0, 1]; `None` for full power.
    pub grid_export_rates: Option<Vec<f64>>,
    /// `pv_charge_switchable`.
    pub pv_charge_switchable: bool,
}

/// `request/devices.py:ElectricDevices`: the electrical devices of the planning problem,
/// in plan order.
///
/// `vehicle_settings` of the reference is left out: only the resolver reads it.
pub struct ElectricDevices<'a> {
    /// `batteries`: house batteries.
    pub batteries: Vec<StorageParams>,
    /// `battery_ids`: their device ids.
    pub battery_ids: Vec<String>,
    /// `vehicles`: electric vehicles.
    pub vehicles: Vec<StorageParams>,
    /// `vehicle_ids`.
    pub vehicle_ids: Vec<String>,
    /// `inverters`: inverters, each attached to its battery by index.
    pub inverters: Vec<InverterParams>,
    /// `inverter_ids`.
    pub inverter_ids: Vec<String>,
    /// `appliances`: parameters of the household appliances.
    pub appliances: Vec<ApplianceParams>,
    /// `appliance_inputs`: their runs and allowed start slots.
    pub appliance_inputs: Vec<ApplianceInput<'a>>,
    /// `appliance_ids`.
    pub appliance_ids: Vec<String>,
    /// `vehicle_targets`: charge target per vehicle (`None` where none is active).
    pub vehicle_targets: Vec<Option<VehicleTarget>>,
    /// `full_charge_targets`: periodic full charge per battery (`None` where not due).
    pub full_charge_targets: Vec<Option<FullChargeTarget>>,
    /// `reserve_targets`: reserve for unplanned consumption per battery.
    pub reserve_targets: Vec<Option<ReserveTargets>>,
    /// `battery_settings`: the settings behind the batteries (for the search levels).
    pub battery_settings: Vec<BatterySearchSettings>,
    /// `charge_rates`: positive grid charge levels of all batteries, ascending.
    pub charge_rates: Vec<f64>,
    /// `warnings`: notes on inputs that were replaced or adjusted while resolving.
    pub warnings: Vec<PlanningWarning>,
}

impl Default for ElectricDevices<'_> {
    /// The defaults of the dataclass: no devices, charge rates `(1.0,)`.
    fn default() -> Self {
        Self {
            batteries: Vec::new(),
            battery_ids: Vec::new(),
            vehicles: Vec::new(),
            vehicle_ids: Vec::new(),
            inverters: Vec::new(),
            inverter_ids: Vec::new(),
            appliances: Vec::new(),
            appliance_inputs: Vec::new(),
            appliance_ids: Vec::new(),
            vehicle_targets: Vec::new(),
            full_charge_targets: Vec::new(),
            reserve_targets: Vec::new(),
            battery_settings: Vec::new(),
            charge_rates: vec![1.0],
            warnings: Vec::new(),
        }
    }
}

impl ElectricDevices<'_> {
    /// Positive charge levels of all house batteries, as in `DeviceResolver.resolve`.
    pub fn collect_charge_rates(&mut self) {
        let mut rates: Vec<_> = self
            .batteries
            .iter()
            .flat_map(|b| b.charge_rates.iter().copied())
            .filter(|r| *r > 0.0)
            .collect();
        rates.sort_by(f64::total_cmp);
        rates.dedup();
        if rates.is_empty() {
            rates.push(1.0);
        }
        self.charge_rates = rates;
    }
}

impl<'a> ElectricDevices<'a> {
    /// Append the model and fixed load of one scheduled appliance.
    pub fn add_appliance(&mut self, id: String, input: ApplianceInput<'a>) {
        let model = &input.model;
        self.appliances.push(ApplianceParams {
            run_energy_wh: model.run_energy_wh.clone(),
            pinned_load_wh: model.run_in_progress().then(|| model.pinned_load.clone()),
        });
        self.appliance_ids.push(id);
        self.appliance_inputs.push(input);
    }
}
