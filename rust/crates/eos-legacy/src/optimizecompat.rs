//! Runtime overrides and hourly planning of `server/rest/optimizecompat.py`.
use eos_appliance::appliancescheduling::{
    ApplianceSettings, ApplianceTimes, DeadlinePolicy, ScheduleMode,
};
use eos_appliance::pynum::Int;
use eos_devsettings::common::{field, float_of, instance, int_of, str_dict};
use eos_devsettings::homeappliancesettings::home_appliance_common_settings;
use eos_kernel::{PlanningProblem, PlanningProblemArgs};
use eos_models::{appliance::ApplianceParams, inverter::InverterParams, storage::StorageParams};
use eos_objective::objective::{ObjectiveSettings, TerminalValueSettings, VehicleTarget};
use eos_optimization::grid::{GridSizes, add_hours, build_time_grid, slice_forecasts};
use eos_optimization::planner::{APPLIANCE_COUNT_INVALID, APPLIANCE_NOT_PLANNED};
use eos_optimization::request::RuntimeForecasts;
use eos_optimization::requestmodel::RunInputs;
use eos_optimization::task::PlanningTask;
use eos_optimization::{Error, Result};
use eos_pydantic::model::model_validate;
use eos_pydantic::value::{ModelInstance, Value};
use eos_search::settings::{ApplianceSchedule, SearchSettings, SearchSpace};
use eos_time::datetime::{DateTime, Replace};
use eos_timewindow::configabc::{TimeWindow, ValueTimeWindow};
use eos_timewindow_model::configabc::SequenceFields;

pub(crate) fn invalid() -> Error {
    Error::value("Expected validated optimization request.")
}
pub(crate) fn number(m: &ModelInstance, key: &str) -> Result<f64> {
    float_of(field(m, key)).ok_or_else(invalid)
}
pub(crate) fn numbers(value: &Value) -> Result<Vec<f64>> {
    let Value::List(items) = value else {
        return Err(invalid());
    };
    items
        .iter()
        .map(|v| float_of(v).ok_or_else(invalid))
        .collect()
}

/// Extra data from a validated POST /v1/optimize, used only at publication.
#[derive(Default)]
pub struct Compatibility {
    pub(crate) temperatures: Option<Vec<Option<f64>>>,
}

impl Compatibility {
    /// Translate overrides without using the deprecated genome as a warm start.
    pub fn from_model(body: &Value) -> Result<(RunInputs, Self)> {
        let m = instance(body).ok_or_else(invalid)?;
        let f = instance(field(m, "forecasts")).ok_or_else(invalid)?;
        let series = |name| match field(f, name) {
            Value::None => Ok(None),
            v => numbers(v).map(Some),
        };
        let mut inputs = RunInputs {
            forecasts: RuntimeForecasts {
                pv_forecast_wh: series("pv_forecast_wh")?,
                total_load: series("total_load")?,
                electricity_price_per_wh: series("electricity_price_per_wh")?,
                feed_in_tariff_per_wh: series("feed_in_tariff_per_wh")?,
            },
            ..Default::default()
        };
        let Value::Dict(soc) = field(m, "soc") else {
            return Err(invalid());
        };
        for (key, value) in soc.iter() {
            inputs
                .observations
                .soc
                .insert(key.str(), float_of(value).ok_or_else(invalid)?);
        }
        let temperatures = match field(f, "temperature_forecast") {
            Value::List(items) => Some(items.iter().map(float_of).collect()),
            _ => None,
        };
        Ok((inputs, Self { temperatures }))
    }
    pub(crate) fn check(task: &PlanningTask<'_>) -> Result<()> {
        for (group, n) in [
            ("batteries", task.battery_ids.len()),
            ("electric_vehicles", task.vehicle_ids.len()),
            ("inverters", task.inverter_ids.len()),
        ] {
            if n > 1 {
                return Err(Error::value(format!(
                    "/v1/optimize supports at most one device in devices.{group}. Use /v1/energy-management/run for multiple devices."
                )));
            }
        }
        for warning in &task.warnings {
            let reduced = warning.code == "appliance_cycles_reduced";
            if warning.code == APPLIANCE_COUNT_INVALID {
                return Err(Error::value(&warning.message));
            }
            if !reduced && warning.code != APPLIANCE_NOT_PLANNED {
                continue;
            }
            let index = warning
                .devices
                .first()
                .and_then(|id| task.appliance_ids.iter().position(|v| v == id));
            if index.is_none()
                || (reduced
                    && index
                        .and_then(|i| task.appliance_pinned_end_slots.get(i))
                        .copied()
                        .unwrap_or(0)
                        == 0)
            {
                return Err(Error::value(&warning.message));
            }
        }
        Ok(())
    }
}

pub(crate) fn hourly_start(now: &DateTime, hour: Option<i64>) -> Result<DateTime> {
    let mut start = now.start_of("hour")?;
    if let Some(hour) = hour {
        if !(0..=23).contains(&hour) {
            return Err(Error::value("start_hour must be in [0, 23]."));
        }
        start = start.set(&Replace {
            hour: Some(hour),
            ..Default::default()
        })?;
        if start.date() < now.date() || i64::from(start.n.hour) < hour {
            start = add_hours(&start, 1)?;
        }
    }
    Ok(start)
}

fn storage(m: &ModelInstance, vehicle: bool) -> Result<StorageParams> {
    let id = field(m, "device_id").str();
    let min = number(m, "min_soc_percentage")?;
    let max = number(m, "max_soc_percentage")?;
    if min > max {
        return Err(Error::value(format!(
            "{id}: minimum SoC exceeds maximum SoC."
        )));
    }
    let mut s = StorageParams::new(number(m, "capacity_wh")?);
    if let Value::List(values) = field(m, "charge_rates")
        && !values.is_empty()
    {
        if values.len() > 256 {
            return Err(Error::value("Too many charge rates."));
        }
        s.charge_rates = numbers(field(m, "charge_rates"))?;
        if s.charge_rates.iter().any(|r| !(0.0..=1.0).contains(r)) {
            return Err(Error::value(format!(
                "{id}: charge rates must be finite factors in [0, 1]."
            )));
        }
    }
    s.initial_soc_pct = number(m, "initial_soc_percentage")?;
    s.min_soc_pct = if vehicle { 0.0 } else { min };
    s.max_soc_pct = max;
    s.charging_efficiency = number(m, "charging_efficiency")?;
    s.discharging_efficiency = number(m, "discharging_efficiency")?;
    s.max_charge_power_w = float_of(field(m, "max_charge_power_w")).unwrap_or(s.capacity_wh);
    s.max_discharge_power_w = if vehicle {
        0.0
    } else {
        float_of(field(m, "max_discharge_power_w")).unwrap_or(s.max_charge_power_w)
    };
    s.is_vehicle = vehicle;
    Ok(s)
}

// Only these attributes can be supplied for the legacy dishwasher.
struct Dishwasher {
    id: String,
    consumption: Int,
    duration: i64,
    windows: Option<Vec<TimeWindow>>,
}
impl ApplianceSettings for Dishwasher {
    fn device_id(&self) -> &str {
        &self.id
    }
    fn schedule_mode(&self) -> ScheduleMode {
        ScheduleMode::Once
    }
    fn earliest_start_datetime(&self) -> Option<&DateTime> {
        None
    }
    fn deadline_datetime(&self) -> Option<&DateTime> {
        None
    }
    fn deadline_policy(&self) -> DeadlinePolicy {
        DeadlinePolicy::BestEffort
    }
    fn effective_num_cycles(&self) -> eos_timewindow::Result<Int> {
        Ok(Int::from(1_i64))
    }
    fn min_cycle_gap_h(&self) -> Int {
        Int::zero()
    }
    fn time_windows(&self) -> Option<&[TimeWindow]> {
        self.windows.as_deref()
    }
    fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]> {
        None
    }
    fn load_profile_power_w(&self) -> Option<&[f64]> {
        None
    }
    fn load_profile_interval_seconds(&self) -> Option<Int> {
        None
    }
    fn duration_h(&self) -> Option<i64> {
        Some(self.duration)
    }
    fn consumption_wh(&self) -> Option<Int> {
        Some(self.consumption.clone())
    }
}

struct HourlyAppliance {
    id: String,
    starts: Vec<i64>,
    energy: Vec<f64>,
}

fn hourly_appliance(m: &ModelInstance, start: &DateTime, control: i64) -> Result<HourlyAppliance> {
    // Validate again as HomeApplianceCommonSettings (in particular, duration <=24).
    let data = str_dict(
        ["device_id", "consumption_wh", "duration_h"]
            .into_iter()
            .map(|k| (k, field(m, k).clone()))
            .collect(),
    );
    model_validate(&home_appliance_common_settings(), &data, None)?;
    let windows = instance(field(m, "time_windows"))
        .map(|model| {
            let sequence = SequenceFields::of(model).map_err(|e| Error::value(e.message))?;
            if sequence.len() > 1024 {
                return Err(Error::value("Too many time windows."));
            }
            Ok(sequence.to_plain().ok_or_else(invalid)?.windows)
        })
        .transpose()?;
    let device = Dishwasher {
        id: field(m, "device_id").str(),
        duration: int_of(field(m, "duration_h")).ok_or_else(invalid)?,
        consumption: Int::from(int_of(field(m, "consumption_wh")).ok_or_else(invalid)?),
        windows,
    };
    let today = 24 - i64::from(start.n.hour);
    let slots = today + 24 + device.duration;
    let mut times = ApplianceTimes::new(&device, 1.0, slots, Int::zero(), None, false, false)?;
    let allowed = times.allowed_start_slots(start, &Int::zero(), slots, None)?;
    let windowed = device
        .windows
        .as_ref()
        .is_some_and(|windows| !windows.is_empty());
    let mut starts: Vec<_> = allowed
        .iter()
        .copied()
        .filter(|&s| s < today && (windowed || s + times.run_slots <= control))
        .collect();
    if starts.is_empty() {
        starts.extend(allowed.into_iter().find(|&s| s >= today));
    }
    let first = *starts.first().ok_or_else(|| {
        Error::value(format!(
            "{}: no hourly start fits its time windows.",
            device.id
        ))
    })?;
    starts.retain(|&s| s + times.run_slots <= control);
    if starts.is_empty() {
        starts.push(first);
    }
    let mut energy = times.run_energy_wh;
    energy.truncate((control - starts[0]).max(0) as usize);
    Ok(HourlyAppliance {
        id: device.id,
        energy,
        starts,
    })
}

/// Build a request-local task and the start named for a dishwasher beyond its horizon.
pub(crate) fn hourly_task(
    body: &Value,
    start: &DateTime,
) -> Result<(PlanningTask<'static>, Option<i64>)> {
    let m = instance(body).ok_or_else(invalid)?;
    let [mut battery, ev, inverter, dishwasher] =
        ["pv_battery", "ev", "inverter", "dishwasher"].map(|k| instance(field(m, k)));
    let mut ids = std::collections::HashSet::new();
    for d in [battery, ev, inverter, dishwasher].into_iter().flatten() {
        if !ids.insert(field(d, "device_id").str()) {
            return Err(Error::value("Device IDs in the request must be unique."));
        }
    }
    if inverter.is_none() {
        battery = None;
    }
    if let (Some(b), Some(inv)) = (battery, inverter)
        && field(inv, "battery_id").as_str_like() != field(b, "device_id").as_str_like()
    {
        return Err(Error::value(
            "The request inverter battery_id must match the request battery device_id.",
        ));
    }
    let supplied = instance(field(m, "ems")).ok_or_else(invalid)?;
    let first = i64::from(start.n.hour);
    let Value::List(pv) = field(supplied, "pv_forecast_wh") else {
        return Err(invalid());
    };
    let hours = pv.len() as i64;
    if hours <= first {
        return Err(Error::value(format!(
            "The hourly forecasts must cover start_hour {first} and at least one slot."
        )));
    }
    if hours > 1024 {
        return Err(Error::value(
            "Hourly optimization horizon exceeds 1024 hours.",
        ));
    }
    let mut grid = build_time_grid(
        &GridSizes {
            interval_seconds: 3600,
            horizon_hours: hours - first,
            tail_horizon_hours: 0,
            prediction_hours: Some(hours),
        },
        start,
        start,
    )?;
    grid.first = first;
    let tariff = field(supplied, "feed_in_tariff_per_wh");
    let tariffs = if let Some(rate) = float_of(tariff) {
        vec![rate; pv.len()]
    } else {
        numbers(tariff)?
    };
    let generation = if inverter.is_some() {
        numbers(field(supplied, "pv_forecast_wh"))?
    } else {
        vec![0.0; pv.len()]
    };
    let forecasts = slice_forecasts(
        &grid,
        &generation,
        &numbers(field(supplied, "total_load"))?,
        &numbers(field(supplied, "electricity_price_per_wh"))?,
        &tariffs,
    )?;
    let mut problem = PlanningProblemArgs::new(
        1.0,
        forecasts.pv_wh.clone(),
        forecasts.load_wh.clone(),
        forecasts.price_per_wh.clone(),
        forecasts.tariff_per_wh.clone(),
    );
    let mut space = SearchSpace::default();
    let mut appliance_ids = vec![];
    let mut outside = None;
    if let Some(m) = dishwasher {
        let d = hourly_appliance(m, start, grid.control_slots)?;
        if d.energy.is_empty() {
            outside = d.starts.first().map(|s| s + first);
        } else {
            appliance_ids.push(d.id);
            problem.appliances.push(ApplianceParams {
                run_energy_wh: d.energy,
                pinned_load_wh: None,
            });
            space
                .appliances
                .push(ApplianceSchedule::new(vec![d.starts]));
        }
    }
    let mut objective = ObjectiveSettings {
        terminal_value: TerminalValueSettings {
            fixed_price_per_wh: number(supplied, "price_per_wh_battery")?,
            ..Default::default()
        },
        ..Default::default()
    };
    if let Some(b) = battery {
        problem.batteries.push(storage(b, false)?);
    }
    if let Some(v) = ev {
        problem.vehicles.push(storage(v, true)?);
        objective
            .vehicle_targets
            .push(Some(VehicleTarget::new(number(v, "min_soc_percentage")?)));
    }
    let mut inv = InverterParams::new(0.0);
    inv.battery_index = battery.map(|_| 0);
    if let Some(i) = inverter {
        inv.max_power_w = number(i, "max_power_wh")?;
        inv.dc_to_ac_efficiency = number(i, "dc_to_ac_efficiency")?;
        inv.ac_to_dc_efficiency = number(i, "ac_to_dc_efficiency")?;
        inv.max_ac_charge_power_w = float_of(field(i, "max_ac_charge_power_w"));
    }
    problem.inverters.push(inv);
    let names =
        |m: Option<&ModelInstance>| m.into_iter().map(|d| field(d, "device_id").str()).collect();
    Ok((
        PlanningTask {
            problem: PlanningProblem::new(problem).map_err(|e| Error::of(&e))?,
            objective,
            search: SearchSettings {
                discharge_levels: vec![1.0],
                pv_charge_switchable: false,
                ..Default::default()
            },
            space,
            grid,
            forecasts,
            battery_ids: names(battery),
            vehicle_ids: names(ev),
            inverter_ids: names(inverter),
            appliance_pinned_end_slots: vec![0; appliance_ids.len()],
            appliance_ids,
            thermal: vec![],
            appliance_inputs: vec![],
            warnings: vec![],
        },
        outside,
    ))
}
