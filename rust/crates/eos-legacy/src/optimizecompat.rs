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
use eos_optimization::forecast::MAX_FORECAST_SLOTS;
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
fn number(m: &ModelInstance, key: &str) -> Result<f64> {
    float_of(field(m, key)).ok_or_else(invalid)
}
pub(crate) fn numbers(value: &Value) -> Result<Vec<f64>> {
    let Value::List(items) = value else {
        return Err(invalid());
    };
    check_count(
        "Optimization series",
        items.len(),
        MAX_FORECAST_SLOTS,
        "values",
    )?;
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
            Value::List(items) if items.len() <= MAX_FORECAST_SLOTS => {
                Some(items.iter().map(float_of).collect())
            }
            _ => None,
        };
        Ok((inputs, Self { temperatures }))
    }
    /// Reject unsupported device counts and unresolved appliance requests.
    ///
    /// # Errors
    /// Returns the same validation error as the configured compatibility resolver.
    pub fn check(task: &PlanningTask<'_>) -> Result<()> {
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
            sequence
                .to_plain()
                .map(|plain| plain.windows)
                .ok_or_else(invalid)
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

fn check_count(name: &str, count: usize, maximum: usize, unit: &str) -> Result<()> {
    if count > maximum {
        return Err(Error::value(format!(
            "{name} has {count} {unit}. Reduce it to at most {maximum} {unit}."
        )));
    }
    Ok(())
}

fn list_size(model: Option<&ModelInstance>, key: &str) -> usize {
    match model.map(|m| field(m, key)) {
        Some(Value::List(items) | Value::Tuple(items)) => items.len(),
        _ => 0,
    }
}

// Check counts before copying forecast series or converting per-window models.
// The equal-length hourly series include the prefix before start_hour.
fn check_hourly_workload(
    hours: usize,
    first: usize,
    battery_rates: usize,
    vehicle_rates: usize,
    windows: usize,
) -> Result<()> {
    if hours <= first {
        return Err(Error::value(format!(
            "The hourly forecasts must cover start_hour {first} and at least one slot."
        )));
    }
    if hours > 1024 {
        return Err(Error::value(format!(
            "Hourly ems forecasts span {hours} hours ({} control slots from start_hour {first}). Shorten all forecast lists to at most 1024 hours.",
            hours - first
        )));
    }
    check_count("pv_battery.charge_rates", battery_rates, 256, "rates")?;
    check_count("ev.charge_rates", vehicle_rates, 256, "rates")?;
    check_count("dishwasher.time_windows", windows, 1024, "windows")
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
        let id = field(d, "device_id").as_str_like().ok_or_else(invalid)?;
        check_count("device_id", id.len(), 4096, "bytes")?;
        if !ids.insert(id) {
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
    // Display-only inputs are kept with the snapshot, including the unused genome.
    for key in ["temperature_forecast", "start_solution"] {
        check_count(key, list_size(Some(m), key), MAX_FORECAST_SLOTS, "values")?;
    }
    let supplied = instance(field(m, "ems")).ok_or_else(invalid)?;
    let first = i64::from(start.n.hour);
    let Value::List(pv) = field(supplied, "pv_forecast_wh") else {
        return Err(invalid());
    };
    let windows = dishwasher.and_then(|d| instance(field(d, "time_windows")));
    check_hourly_workload(
        pv.len(),
        start.n.hour as usize,
        list_size(battery, "charge_rates"),
        list_size(ev, "charge_rates"),
        list_size(windows, "windows"),
    )?;
    let hours = pv.len() as i64;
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

#[cfg(test)]
mod tests {
    use super::*;
    use crate::Legacy;
    use eos_appliance::appliancescheduling::plan_appliance;
    use eos_optimization::{
        planner::{PlanningRun, run_planning},
        request::planning_task,
        requestdevices::ElectricDevices,
        task::PlanningWarning,
    };
    use eos_time::datetimeutil::{Formatted, Input, to_datetime};

    #[test]
    fn hourly_limits_include_the_prefix_and_apply_per_planned_device() {
        check_hourly_workload(1024, 23, 256, 256, 1024).unwrap();
        let error = check_hourly_workload(1025, 23, 0, 0, 0).unwrap_err();
        assert_eq!(error.class, "ValueError");
        assert!(error.message.contains("1025 hours (1002 control slots"));
        assert!(error.message.contains("at most 1024 hours"));
        for (battery, ev, windows, field, counts) in [
            (257, 0, 0, "pv_battery.charge_rates", [257, 256]),
            (0, 257, 0, "ev.charge_rates", [257, 256]),
            (0, 0, 1025, "dishwasher.time_windows", [1025, 1024]),
        ] {
            let error = check_hourly_workload(24, 0, battery, ev, windows).unwrap_err();
            assert_eq!(error.class, "ValueError");
            assert!(error.message.contains(field));
            for count in counts {
                assert!(error.message.contains(&count.to_string()));
            }
        }
    }

    #[test]
    fn configured_appliance_and_warning_policy() -> Result<()> {
        let Formatted::Value(start) = to_datetime(
            &Input::Str("2026-09-16T00:00:00+02:00".into()),
            &Input::Bool(false),
            &Input::Str("Europe/Berlin".into()),
            false,
            false,
        )?
        else {
            panic!()
        };
        let grid = build_time_grid(
            &GridSizes {
                prediction_hours: Some(24),
                interval_seconds: 3600,
                horizon_hours: 4,
                tail_horizon_hours: 0,
            },
            &start,
            &start,
        )?;
        let forecasts = slice_forecasts(
            &grid,
            &[0.; 4],
            &[50.; 4],
            &[0.001, 0.001, 0.0001, 0.0005],
            &[0.; 4],
        )?;
        let mut inverter = InverterParams::new(5000.);
        inverter.battery_index = None;
        let washer = Dishwasher {
            id: "washer".into(),
            consumption: Int::from(400_i64),
            duration: 1,
            windows: None,
        };
        let times = ApplianceTimes::new(
            &washer as &dyn ApplianceSettings,
            1.,
            4,
            Int::zero(),
            None,
            false,
            false,
        )?;
        let mut devices = ElectricDevices {
            inverters: vec![inverter],
            inverter_ids: vec!["inv".into()],
            ..Default::default()
        };
        devices.add_appliance(
            "washer".into(),
            plan_appliance(times, &start, 0, false, false)?,
        );
        let task = planning_task(
            grid,
            forecasts,
            devices,
            vec![],
            vec![],
            vec![],
            &Default::default(),
        )?;
        let mut outcome = run_planning(
            task,
            PlanningRun {
                previous: None,
                changed_devices: &[],
                plan_ttl_seconds: 1800,
                clock: None,
            },
        )?;
        let mut state = Legacy::default();
        let compat = Compatibility::default();
        state.before_publish(&outcome, Some(&compat))?;
        let snapshot = |value: &Value| {
            serde_json::from_str::<serde_json::Value>(
                &eos_pydantic::serialize::model_dump_json(value, &Default::default(), None)
                    .unwrap(),
            )
            .unwrap()
        };
        let slots = snapshot(state.genetic()?.unwrap());
        assert_eq!(
            slots["appliance_starts"]["washer"],
            serde_json::json!(["2026-09-16T02:00:00+02:00"])
        );
        assert_eq!(
            slots["result"]["home_appliance_running"]["washer"],
            serde_json::json!([false, false, true, false])
        );
        assert_eq!(
            slots["result"]["home_appliance_energy_wh"]["washer"],
            serde_json::json!([0., 0., 400., 0.])
        );
        let old = snapshot(state.genetic0()?.unwrap());
        assert_eq!(old["washingstart"], 2);
        assert_eq!(old["parameters"]["dishwasher"]["consumption_wh"], 400);
        outcome.task.warnings.push(PlanningWarning::new(
            "appliance_cycles_reduced",
            "missed cycle",
            vec!["washer".into()],
        ));
        assert_eq!(
            state
                .before_publish(&outcome, Some(&compat))
                .unwrap_err()
                .message,
            "missed cycle"
        );
        assert_eq!(snapshot(state.genetic()?.unwrap()), slots);
        outcome.task.appliance_pinned_end_slots[0] = 1;
        state.before_publish(&outcome, Some(&compat))?;
        let slots = snapshot(state.genetic()?.unwrap());
        assert_eq!(slots["result"]["home_appliance_running"]["washer"][0], true);
        outcome.task.warnings.push(PlanningWarning::new(
            APPLIANCE_COUNT_INVALID,
            "invalid count",
            vec!["washer".into()],
        ));
        assert_eq!(
            state
                .before_publish(&outcome, Some(&compat))
                .unwrap_err()
                .message,
            "invalid count"
        );
        assert_eq!(snapshot(state.genetic()?.unwrap()), slots);
        Ok(())
    }
}
