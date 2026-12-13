//! Civil-hour prefix and elapsed-hour series of `legacysolution.py:genetic0_solution`.
use super::{dict, floats, get, object, optional, starts, take_dict};
use crate::optimizecompat::{invalid, numbers};
use crate::optimizecompatmodels::{CONTROLS, DEVICES, FORECASTS, RESULTS, aliases};
use eos_devsettings::common::{float_of, int_of};
use eos_numeric::py;
use eos_optimization::{
    Error, Result,
    grid::{TimeGrid, add_hours, add_seconds},
    solution::PlanningOutcome,
};
use eos_pydantic::value::{Dict, Value};
use std::{collections::BTreeSet, ops::Range};

fn groups(first: usize, count: usize, per_hour: usize) -> Vec<Range<usize>> {
    let mut result = Vec::new();
    let mut i = 0;
    while i < count {
        let end = count.min(i + per_hour - (first + i) % per_hour);
        result.push(i..end);
        i = end;
    }
    result
}

fn controls(post: &mut Dict, groups: &[Range<usize>], prefix: usize) -> Result<()> {
    for key in [
        "ac_charge",
        "dc_charge",
        "discharge_allowed",
        "ev_charge_hours_float",
    ] {
        let Some(Value::List(series)) = post.get_mut(&key.into()) else {
            continue;
        };
        let zero = if key == "discharge_allowed" {
            0.into()
        } else {
            0.0.into()
        };
        let mut hours = vec![zero; prefix];
        for g in groups {
            let slots = series.get(g.clone()).ok_or_else(invalid)?;
            let first = slots.first().ok_or_else(invalid)?;
            if slots.iter().any(|v| float_of(v) != float_of(first)) {
                return Err(Error::value(
                    "GENETIC0 cannot express a control change within an hour.",
                ));
            }
            hours.push(first.clone());
        }
        *series = hours;
    }
    let charge = get(post, "ev_charge_hours_float").clone();
    if let Some(Value::Dict(ev)) = post.get_mut(&"ev_obj".into())
        && let Value::List(levels) = charge
    {
        ev.insert("hours".into(), (levels.len() as i64).into());
        ev.insert(
            "discharge_array".into(),
            Value::List(vec![0.into(); levels.len()]),
        );
        ev.insert("charge_array".into(), Value::List(levels));
    }
    Ok(())
}

fn aggregate_result(result: &mut Dict, groups: &[Range<usize>], grid: &TimeGrid) -> Result<()> {
    let prices = numbers(get(result, "electricity_price"))?;
    let imports = numbers(get(result, "grid_consumption_wh_per_hour"))?;
    for key in [
        "load_wh_per_hour",
        "revenue_per_hour",
        "home_appliance_wh_per_hour",
        "costs_per_hour",
        "grid_consumption_wh_per_hour",
        "grid_feed_in_wh_per_hour",
        "losses_per_hour",
        "battery_soc_per_hour",
        "ev_soc_per_hour",
    ] {
        let values = numbers(get(result, key))?;
        let mut hours = Vec::new();
        for g in groups {
            let slots = values.get(g.clone()).ok_or_else(invalid)?;
            hours.push(if key.ends_with("soc_per_hour") {
                *slots.first().ok_or_else(invalid)?
            } else {
                py::sum(slots)
            });
        }
        result.insert(key.into(), floats(&hours));
    }
    let mut hourly = Vec::new();
    for g in groups {
        let amounts = imports.get(g.clone()).ok_or_else(invalid)?;
        let mut duration = vec![1.0; amounts.len()];
        if g.start == 0
            && let Some(first) = duration.first_mut()
        {
            *first = grid.first_slot_fraction()?;
        }
        let weights = if py::sum(amounts) > 0.0 {
            amounts
        } else {
            &duration
        };
        let weighted: Vec<_> = prices
            .get(g.clone())
            .ok_or_else(invalid)?
            .iter()
            .zip(weights)
            .map(|(p, w)| p * w)
            .collect();
        hourly.push(py::sum(&weighted) / py::sum(weights));
    }
    result.insert("electricity_price".into(), floats(&hourly));
    for key in [
        "home_appliance_energy_wh",
        "home_appliance_running",
        "feed_in_tariff",
        "Feed_in_tariff",
    ] {
        result.remove(&key.into());
    }
    aliases(result, &RESULTS);
    Ok(())
}

fn mean(values: impl Iterator<Item = Option<f64>>) -> Option<f64> {
    let valid: Vec<_> = values.flatten().filter(|v| v.is_finite()).collect();
    (!valid.is_empty()).then(|| py::sum(&valid) / valid.len() as f64)
}

fn aggregate_forecasts(parameters: &mut Dict, grid: &TimeGrid, missing: &mut Dict) -> Result<()> {
    let per = grid.slots_per_hour() as usize;
    let elapsed = grid.first as usize / per;
    let mut past = vec![Vec::new(); grid.start.n.hour as usize];
    for i in 0..elapsed {
        let hour = add_hours(&grid.origin, i as i64)?.n.hour as usize;
        if let Some(group) = past.get_mut(hour) {
            group.push(i)
        }
    }
    let mut gaps = Dict::new();
    for (key, values) in missing.iter() {
        let Value::List(values) = values else {
            return Err(invalid());
        };
        let mut hours = BTreeSet::new();
        for v in values {
            let i = int_of(v).ok_or_else(invalid)?;
            let hour = i as usize / per;
            if hour == elapsed || past.iter().flatten().any(|&h| h == hour) {
                hours.insert(i64::from(
                    add_seconds(&grid.origin, i * grid.interval_seconds)?.n.hour,
                ));
            }
        }
        if !hours.is_empty() {
            gaps.insert(
                key.clone(),
                Value::List(hours.into_iter().map(Value::from).collect()),
            )
        }
    }
    *missing = gaps;
    if let Some(Value::List(values)) = parameters.get_mut(&"temperature_forecast".into()) {
        let hours: Vec<_> = values
            .chunks(per)
            .map(|g| mean(g.iter().map(float_of)))
            .collect();
        *values = past
            .iter()
            .map(|g| optional(mean(g.iter().map(|&i| hours.get(i).copied().flatten()))))
            .chain(hours.iter().skip(elapsed).copied().map(optional))
            .collect();
    }
    let Some(Value::Dict(ems)) = parameters.get_mut(&"ems".into()) else {
        return Err(invalid());
    };
    for (key, _) in FORECASTS {
        if !matches!(get(ems, key), Value::List(_)) {
            continue;
        }
        let values = numbers(get(ems, key))?;
        let energy = matches!(key, "pv_forecast_wh" | "total_load");
        let aggregate = |v: &[f64]| py::sum(v) / if energy { 1.0 } else { v.len().max(1) as f64 };
        let hours: Vec<_> = values.chunks(per).map(aggregate).collect();
        let mut result = Vec::new();
        for g in &past {
            let prev = g
                .iter()
                .map(|&i| hours.get(i).copied().ok_or_else(invalid))
                .collect::<Result<Vec<_>>>()?;
            result.push(aggregate(&prev));
        }
        result.extend(hours.into_iter().skip(elapsed));
        ems.insert(key.into(), floats(&result));
    }
    aliases(ems, &FORECASTS);
    Ok(())
}

fn hourly_parameters(source: &Dict, o: &PlanningOutcome<'_>) -> Result<Dict> {
    let mut parameters = object(
        [
            "ems",
            "pv_battery",
            "ev",
            "inverter",
            "dishwasher",
            "temperature_forecast",
            "start_solution",
        ]
        .map(|k| (k, get(source, k).clone())),
    );
    for key in ["pv_battery", "ev", "inverter"] {
        if let Some(Value::Dict(d)) = parameters.get_mut(&key.into()) {
            for name in [
                "grid_export_rates",
                "levelized_cost_of_storage_kwh",
                "min_soc_deadline_datetime",
                "min_soc_max_duration_h",
                "dc_to_ac_efficiency_curve",
                "ac_charge_limits_total_charge",
                "dc_to_ac_efficiency_reference_load_fraction",
            ] {
                d.remove(&name.into());
            }
        }
    }
    if !o.task.appliance_ids.is_empty() {
        let times = &o.task.appliance_inputs.first().ok_or_else(invalid)?.model;
        let s = times.settings;
        let n = starts(o, 0)?.len() + usize::from(times.pinned_start_datetime.is_some());
        if n > 1
            || s.consumption_wh().is_none()
            || s.duration_h().is_none()
            || s.cycle_time_windows().is_some_and(|v| !v.is_empty())
            || s.load_profile_power_w().is_some_and(|v| !v.is_empty())
        {
            return Err(Error::value(
                "GENETIC0 requires an appliance with one fixed-duration, flat-power run.",
            ));
        }
        let Value::List(items) = get(source, "home_appliances") else {
            return Err(invalid());
        };
        let app = dict(items.first().ok_or_else(invalid)?)?;
        let mut d = object(
            ["device_id", "hours", "consumption_wh", "duration_h"]
                .map(|k| (k, get(app, k).clone())),
        );
        d.insert(
            "time_windows".into(),
            get(app, "shared_time_windows").clone(),
        );
        parameters.insert("dishwasher".into(), Value::Dict(d));
    }
    aliases(&mut parameters, &DEVICES);
    Ok(parameters)
}

pub(crate) fn genetic0(o: &PlanningOutcome<'_>, source: &Value) -> Result<Value> {
    let grid = &o.task.grid;
    if o.task.appliance_ids.len() > 1 || o.plan.battery_export.as_slice().iter().any(|v| *v != 0.0)
    {
        return Err(Error::value(
            "GENETIC0 supports one appliance and has no battery grid-export instruction.",
        ));
    }
    let source = dict(source)?;
    let mut parameters = hourly_parameters(dict(get(source, "parameters"))?, o)?;
    let mut post = object(
        [
            "ac_charge",
            "dc_charge",
            "discharge_allowed",
            "ev_charge_hours_float",
            "result",
            "ev_obj",
            "start_solution",
            "washingstart",
        ]
        .map(|k| (k, get(source, k).clone())),
    );
    let prefix = grid.start.n.hour as usize;
    if !matches!(grid.interval_seconds, 900 | 3600)
        || grid.first < 0
        || grid.first > 100
        || grid.control_slots != o.task.problem.slots() as i64
    {
        return Err(invalid());
    }
    let per = grid.slots_per_hour();
    let groups = groups(
        grid.first as usize,
        grid.control_slots as usize,
        per as usize,
    );
    controls(&mut post, &groups, prefix)?;
    if let Some(app) = o.task.appliance_inputs.first() {
        let start = match &app.model.pinned_start_datetime {
            Some(dt) => Some(dt.clone()),
            None => starts(o, 0)?
                .first()
                .map(|&slot| grid.slot_start(slot))
                .transpose()?,
        };
        if let Some(start) = start {
            let slot = grid.slot_of(&start, false)?;
            if start.n.minute != 0 || start.n.second != 0 || slot < 0 {
                return Err(Error::value(
                    "GENETIC0 requires an appliance start on a future hourly boundary.",
                ));
            }
            post.insert(
                "washingstart".into(),
                (prefix as i64 + (grid.first % per + slot) / per).into(),
            );
        }
    }
    let mut result = take_dict(&mut post, "result")?;
    aggregate_result(&mut result, &groups, grid)?;
    post.insert("result".into(), Value::Dict(result));
    let mut gaps = match get(source, "missing_forecast_slots") {
        Value::Dict(d) => d.clone(),
        _ => Dict::new(),
    };
    aggregate_forecasts(&mut parameters, grid, &mut gaps)?;
    let mut answer = super::finish(
        post,
        parameters,
        prefix,
        gaps,
        float_of(get(source, "peak_shaving_threshold_w")),
    );
    aliases(&mut answer, &CONTROLS);
    Ok(Value::Dict(answer))
}
