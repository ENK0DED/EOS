//! Resolved equipment of `optimizecompat.py:_configured_parameters`.
use super::{
    Compatibility, Dict, Result, Value, floats, invalid, moment, object, optional, rounded,
};
use eos_appliance::appliancescheduling::{DeadlinePolicy, ScheduleMode};
use eos_appliance::pynum::Int;
use eos_devsettings::common::str_dict;
use eos_models::storage::StorageParams;
use eos_optimization::{
    Error,
    task::{ApplianceInput, PlanningTask},
};
use eos_time::datetimeutil::time_serialize;
use eos_timewindow::configabc::{DayOfWeek, TimeWindow};

fn window(w: &TimeWindow) -> Result<Dict> {
    Ok(object([
        ("start_time", time_serialize(Some(&w.start_time))?.into()),
        (
            "duration",
            TimeWindow::serialize_duration(&w.duration)
                .map_err(|e| Error::of(&e))?
                .into(),
        ),
        (
            "end_time",
            optional(
                w.end_time
                    .as_ref()
                    .map(|t| time_serialize(Some(t)))
                    .transpose()?,
            ),
        ),
        (
            "day_of_week",
            match &w.day_of_week {
                Some(DayOfWeek::Int(i)) => (*i).into(),
                Some(DayOfWeek::Str(s)) => s.clone().into(),
                None => Value::None,
            },
        ),
        (
            "date",
            optional(w.date.as_ref().map(|date| date.isoformat())),
        ),
        ("month", optional(w.month)),
        ("locale", optional(w.locale.clone())),
    ]))
}
fn sequence(windows: Option<Vec<Value>>) -> Value {
    windows.map_or(Value::None, |items| {
        str_dict(vec![("windows", Value::List(items))])
    })
}
fn integer(n: &Int) -> Result<Value> {
    n.to_i64().map(Into::into).ok_or_else(invalid)
}
fn appliance(input: &ApplianceInput<'_>) -> Result<Value> {
    let times = &input.model;
    let s = times.settings;
    let cycles = s
        .cycle_time_windows()
        .map(|items| {
            items
                .iter()
                .map(|w| {
                    let mut value = window(&w.window)?;
                    value.insert("value".into(), optional(w.value));
                    Ok(Value::Dict(value))
                })
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    let shared = s
        .time_windows()
        .map(|items| {
            items
                .iter()
                .map(|w| window(w).map(Value::Dict))
                .collect::<Result<Vec<_>>>()
        })
        .transpose()?;
    Ok(str_dict(vec![
        ("device_id", s.device_id().into()),
        ("hours", Value::None),
        (
            "consumption_wh",
            s.consumption_wh()
                .as_ref()
                .map(integer)
                .transpose()?
                .unwrap_or(Value::None),
        ),
        ("duration_h", optional(s.duration_h())),
        ("num_cycles", integer(&times.num_cycles)?),
        ("completed_cycles", integer(&times.completed_cycles)?),
        ("min_cycle_gap_h", integer(&s.min_cycle_gap_h())?),
        ("time_windows", sequence(cycles)),
        ("shared_time_windows", sequence(shared)),
        (
            "load_profile_power_w",
            s.load_profile_power_w().map_or(Value::None, floats),
        ),
        (
            "load_profile_interval_seconds",
            s.load_profile_interval_seconds()
                .as_ref()
                .map(integer)
                .transpose()?
                .unwrap_or(Value::None),
        ),
        (
            "schedule_mode",
            match s.schedule_mode() {
                ScheduleMode::Once => "ONCE",
                ScheduleMode::Daily => "DAILY",
            }
            .into(),
        ),
        (
            "earliest_start_datetime",
            s.earliest_start_datetime()
                .map(moment)
                .transpose()?
                .unwrap_or(Value::None),
        ),
        (
            "deadline_datetime",
            s.deadline_datetime()
                .map(moment)
                .transpose()?
                .unwrap_or(Value::None),
        ),
        (
            "deadline_policy",
            match s.deadline_policy() {
                DeadlinePolicy::Strict => "STRICT",
                DeadlinePolicy::BestEffort => "BEST_EFFORT",
            }
            .into(),
        ),
    ]))
}

fn storage(id: &str, s: &StorageParams) -> Result<Dict> {
    Ok(object([
        ("device_id", id.into()),
        ("hours", Value::None),
        ("capacity_wh", rounded(s.capacity_wh)?),
        ("charging_efficiency", s.charging_efficiency.into()),
        ("discharging_efficiency", s.discharging_efficiency.into()),
        ("max_charge_power_w", s.max_charge_power_w.into()),
        ("initial_soc_percentage", rounded(s.initial_soc_pct)?),
        ("min_soc_percentage", rounded(s.min_soc_pct)?),
        ("max_soc_percentage", rounded(s.max_soc_pct)?),
        ("charge_rates", floats(&s.charge_rates)),
        ("grid_export_rates", Value::None),
    ]))
}

pub(super) fn configured_parameters(
    t: &PlanningTask<'_>,
    compat: Option<&Compatibility>,
) -> Result<Dict> {
    let p = &t.problem;
    let f = &t.forecasts;
    let (pv, load, prices, tariffs) = match &f.midnight_series {
        Some([pv, load, prices, tariffs]) => (pv, load, prices, tariffs),
        None => (&f.pv_wh, &f.load_wh, &f.price_per_wh, &f.tariff_per_wh),
    };
    let ems = str_dict(vec![
        ("pv_forecast_wh", floats(pv)),
        ("electricity_price_per_wh", floats(prices)),
        ("feed_in_tariff_per_wh", floats(tariffs)),
        (
            "price_per_wh_battery",
            t.objective.terminal_value.fixed_price_per_wh.into(),
        ),
        ("total_load", floats(load)),
    ]);
    let battery = if let Some(id) = t.battery_ids.first() {
        let b = p.batteries.first().ok_or_else(invalid)?;
        let mut d = storage(id, b)?;
        d.insert(
            "grid_export_rates".into(),
            floats(&t.search.export_levels_of(0)),
        );
        d.insert(
            "levelized_cost_of_storage_kwh".into(),
            b.lcos_per_kwh.into(),
        );
        Value::Dict(d)
    } else {
        Value::None
    };
    let vehicle = if let Some(id) = t.vehicle_ids.first() {
        let mut d = storage(id, p.vehicles.first().ok_or_else(invalid)?)?;
        let target = t.objective.vehicle_targets.first().and_then(Option::as_ref);
        if let Some(target) = target {
            d.insert("min_soc_percentage".into(), rounded(target.target_soc_pct)?);
        }
        let deadline = target
            .and_then(|target| target.deadline_slot)
            .map(|slot| moment(&t.grid.slot_start(slot)?))
            .transpose()?;
        d.insert(
            "min_soc_deadline_datetime".into(),
            deadline.unwrap_or(Value::None),
        );
        d.insert("min_soc_max_duration_h".into(), Value::None);
        Value::Dict(d)
    } else {
        Value::None
    };
    let i = p.inverters.first().ok_or_else(invalid)?;
    let curve = i
        .dc_to_ac_efficiency_curve
        .as_ref()
        .map(|v| Value::List(v.iter().map(|&(x, y)| floats(&[x, y])).collect()));
    let inverter = str_dict(vec![
        (
            "device_id",
            t.inverter_ids.first().ok_or_else(invalid)?.clone().into(),
        ),
        ("hours", Value::None),
        ("max_power_wh", i.max_power_w.into()),
        ("battery_id", optional(t.battery_ids.first().cloned())),
        ("ac_to_dc_efficiency", i.ac_to_dc_efficiency.into()),
        ("dc_to_ac_efficiency", i.dc_to_ac_efficiency.into()),
        ("max_ac_charge_power_w", optional(i.max_ac_charge_power_w)),
        ("dc_to_ac_efficiency_curve", curve.unwrap_or(Value::None)),
        (
            "ac_charge_limits_total_charge",
            i.ac_charge_limits_total_charge.into(),
        ),
        (
            "dc_to_ac_efficiency_reference_load_fraction",
            i.dc_to_ac_efficiency_reference_load_fraction.into(),
        ),
    ]);
    let temperatures = compat
        .and_then(|c| c.temperatures.as_ref())
        .filter(|v| f.midnight_series.is_some() && v.len() == pv.len())
        .or(f.display_temperatures.as_ref());
    Ok(object([
        ("ems", ems),
        ("pv_battery", battery),
        ("inverter", inverter),
        ("ev", vehicle),
        ("dishwasher", Value::None),
        (
            "home_appliances",
            Value::List(
                t.appliance_inputs
                    .iter()
                    .map(appliance)
                    .collect::<Result<_>>()?,
            ),
        ),
        (
            "temperature_forecast",
            temperatures.map_or(Value::None, |v| {
                Value::List(v.iter().copied().map(optional).collect())
            }),
        ),
        ("forecast_interval_seconds", t.grid.interval_seconds.into()),
        ("start_solution", Value::None),
        ("start_solution_datetime", Value::None),
    ]))
}
