//! Slot and hourly projections of `server/rest/{optimizecompat,legacysolution}.py`.

mod aggregate;
mod parameters;
pub(crate) use aggregate::genetic0;

use crate::Compatibility;
use crate::optimizecompat::invalid;
use crate::optimizecompatmodels::{CONTROLS, DEVICES, FORECASTS, RESULTS, aliases};
use eos_devsettings::common::{field, float_of, instance, str_dict};
use eos_numeric::{NdArray, py};
use eos_optimization::{
    Error, Result,
    solution::{PlanningOutcome, appliance_energy, appliance_running, json_dump},
    solutionmodel::floats,
};
use eos_pydantic::value::{Dict, Value};
use eos_time::datetime::DateTime;

fn object<const N: usize>(items: [(&str, Value); N]) -> Dict {
    Dict::from_str_pairs(
        items
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    )
}
fn dict(value: &Value) -> Result<&Dict> {
    match value {
        Value::Dict(d) => Ok(d),
        _ => Err(invalid()),
    }
}
fn take_dict(d: &mut Dict, k: &str) -> Result<Dict> {
    match d.replace(&k.into(), Value::None) {
        Some(Value::Dict(inner)) => Ok(inner),
        _ => Err(invalid()),
    }
}
fn get<'a>(d: &'a Dict, k: &str) -> &'a Value {
    d.get_str(k).unwrap_or(&Value::None)
}
fn rounded(x: f64) -> Result<Value> {
    py::int((x + 0.5).floor())
        .map(Value::from)
        .ok_or_else(|| Error::value("Storage parameter outside supported range."))
}
fn moment(dt: &DateTime) -> Result<Value> {
    Ok(dt.to_iso8601_string()?.into())
}
fn optional<T: Into<Value>>(v: Option<T>) -> Value {
    v.map_or(Value::None, Into::into)
}
fn flags(v: &[f64]) -> Value {
    Value::List(v.iter().map(|&x| i64::from(x > 0.0).into()).collect())
}
fn row<T>(array: &NdArray<T>, index: usize) -> Result<&[T]> {
    let [rows, cols] = *array.shape() else {
        return Err(invalid());
    };
    if index >= rows {
        return Err(invalid());
    }
    array
        .as_slice()
        .chunks_exact(cols.max(1))
        .nth(index)
        .or_else(|| (cols == 0).then_some(&[][..]))
        .ok_or_else(invalid)
}
fn starts(outcome: &PlanningOutcome<'_>, index: usize) -> Result<Vec<i64>> {
    Ok(row(&outcome.plan.appliance_starts, index)?
        .iter()
        .copied()
        .filter(|s| *s >= 0)
        .collect())
}

pub(crate) fn response(
    o: &PlanningOutcome<'_>,
    prefix: usize,
    outside: Option<i64>,
) -> Result<Dict> {
    let (task, plan, r) = (&o.task, &o.plan, &o.result);
    let slots = task.problem.slots();
    let padded = |array: &NdArray<f64>| -> Result<Vec<f64>> {
        let mut values = vec![0.0; prefix];
        if array.as_slice().is_empty() {
            values.resize(prefix + slots, 0.0)
        } else {
            values.extend_from_slice(row(array, 0)?);
        }
        Ok(values)
    };
    let mut charge = Value::None;
    let mut vehicle = Value::None;
    if let Some(id) = task.vehicle_ids.first() {
        let ev = task.problem.vehicles.first().ok_or_else(invalid)?;
        let values = padded(&plan.vehicle_charge)?;
        charge = floats(&values);
        vehicle = str_dict(vec![
            ("hours", (values.len() as i64).into()),
            ("device_id", id.clone().into()),
            ("charge_array", charge.clone()),
            ("discharge_array", Value::List(vec![0.into(); values.len()])),
            ("discharging_efficiency", ev.discharging_efficiency.into()),
            ("capacity_wh", rounded(ev.capacity_wh)?),
            ("charging_efficiency", ev.charging_efficiency.into()),
            ("max_charge_power_w", rounded(ev.max_charge_power_w)?),
            (
                "soc_wh",
                (*r.final_soc_wh
                    .get(task.battery_ids.len())
                    .ok_or_else(invalid)?)
                .into(),
            ),
            ("initial_soc_percentage", rounded(ev.initial_soc_pct)?),
        ]);
    }
    let washing = if task.appliance_ids.is_empty() {
        outside
    } else {
        starts(o, 0)?.first().map(|slot| slot + prefix as i64)
    };
    let soc = |values: &NdArray<f64>| -> Result<Value> {
        if values.as_slice().is_empty() {
            Ok(floats(&vec![0.0; slots]))
        } else {
            Ok(floats(row(values, 0)?))
        }
    };
    let result = object([
        ("load_wh_per_hour", floats(&r.load_wh)),
        ("ev_soc_per_hour", soc(&r.vehicle_soc_pct)?),
        ("revenue_per_hour", floats(&r.revenue_eur)),
        ("total_losses", r.total_losses_wh.into()),
        ("total_balance", r.total_balance_eur.into()),
        ("total_revenue", r.total_revenue_eur.into()),
        ("total_costs", r.total_cost_eur.into()),
        ("home_appliance_wh_per_hour", floats(&r.appliance_wh)),
        ("costs_per_hour", floats(&r.cost_eur)),
        ("grid_consumption_wh_per_hour", floats(&r.grid_import_wh)),
        ("grid_feed_in_wh_per_hour", floats(&r.grid_export_wh)),
        ("losses_per_hour", floats(&r.losses_wh)),
        ("battery_soc_per_hour", soc(&r.soc_pct)?),
        ("electricity_price", floats(&r.import_price_per_wh)),
    ]);

    Ok(object([
        ("ac_charge", floats(&padded(&plan.battery_grid_charge)?)),
        ("dc_charge", floats(&padded(&plan.battery_pv_charge)?)),
        (
            "discharge_allowed",
            flags(&padded(&plan.battery_discharge_limit)?),
        ),
        ("ev_charge_hours_float", charge),
        ("result", Value::Dict(result)),
        ("ev_obj", vehicle),
        ("start_solution", Value::None),
        ("washingstart", optional(washing)),
    ]))
}

fn numeric_forecasts(parameters: &mut Dict, first: usize, last: usize) -> Result<Dict> {
    let mut missing = Dict::new();
    let mut ems = take_dict(parameters, "ems")?;
    let mut stop = None;
    for name in [
        "pv_forecast_wh",
        "total_load",
        "electricity_price_per_wh",
        "feed_in_tariff_per_wh",
    ] {
        if let Some(Value::List(series)) = ems.get_mut(&name.into()) {
            let mut gaps = vec![];
            for (i, v) in series.iter_mut().enumerate() {
                if !float_of(v).is_some_and(f64::is_finite) {
                    if i < first {
                        gaps.push(Value::from(i as i64));
                        *v = 0.0.into();
                    } else if i < last {
                        return Err(Error::value(
                            "The historical forecast arrays require numeric values during planning.",
                        ));
                    } else {
                        stop = Some(stop.map_or(i, |n: usize| n.min(i)));
                        break;
                    }
                }
            }
            if !gaps.is_empty() {
                missing.insert(name.into(), Value::List(gaps))
            }
        }
    }
    if let Some(n) = stop {
        for (name, _) in FORECASTS {
            if let Some(Value::List(v)) = ems.get_mut(&name.into()) {
                v.truncate(n)
            }
        }
        if let Some(Value::List(v)) = parameters.get_mut(&"temperature_forecast".into()) {
            v.truncate(n)
        }
    }
    aliases(&mut ems, &FORECASTS);
    parameters.insert("ems".into(), Value::Dict(ems));
    Ok(missing)
}

fn finish(
    mut post: Dict,
    mut parameters: Dict,
    start: usize,
    missing: Dict,
    threshold: Option<f64>,
) -> Dict {
    let configured = parameters.get_str("home_appliances").is_some();
    aliases(&mut parameters, &DEVICES);
    post.insert("parameters".into(), Value::Dict(parameters));
    if let Some(limit) = threshold {
        post.insert("peak_shaving_threshold_w".into(), limit.into())
    }

    if !configured {
        post.insert("start_hour".into(), (start as i64).into());
    }
    if !missing.is_empty() {
        post.insert("missing_forecast_slots".into(), Value::Dict(missing))
    }
    if configured {
        post.insert("start_hour".into(), (start as i64).into());
    }
    for k in ["extra_data", "fitness_history", "fixed_seed"] {
        post.insert(k.into(), Value::None)
    }
    post
}

pub(crate) fn hourly_snapshot(body: &Value, post: Dict, prefix: usize) -> Result<Value> {
    let Value::Dict(mut submitted) = json_dump(body)? else {
        return Err(invalid());
    };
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
        .map(|k| (k, submitted.remove(&k.into()).unwrap_or(Value::None))),
    );
    let n = match get(&post, "ac_charge") {
        Value::List(v) => v.len(),
        _ => return Err(invalid()),
    };
    if matches!(get(&parameters, "temperature_forecast"), Value::List(v) if v.len() != n) {
        parameters.insert("temperature_forecast".into(), Value::None)
    }
    if matches!(get(&parameters, "start_solution"), Value::List(v) if v.len() < 2) {
        parameters.insert("start_solution".into(), Value::None)
    }
    for key in ["pv_battery", "ev"] {
        if let Some(Value::Dict(device)) = parameters.get_mut(&key.into()) {
            device.remove(&"max_discharge_power_w".into());
            if float_of(get(device, "max_charge_power_w")) == Some(0.0) {
                return Err(Error::new(
                    "ValidationError",
                    format!("parameters.{key}.max_charge_power_w: Input should be greater than 0."),
                ));
            }
        }
    }
    let gaps = numeric_forecasts(&mut parameters, prefix, n)?;
    let mut payload = finish(post, parameters, prefix, gaps, None);
    aliases(&mut payload, &CONTROLS);
    Ok(Value::Dict(payload))
}

fn representable(o: &PlanningOutcome<'_>) -> Result<()> {
    let task = &o.task;
    let p = &task.problem;
    let error = |msg| Error::new("LegacyRepresentationError", msg);
    if [
        task.battery_ids.len(),
        task.vehicle_ids.len(),
        task.inverter_ids.len(),
    ]
    .into_iter()
    .any(|n| n > 1)
    {
        return Err(error(
            "The historical format supports a single battery, inverter and vehicle.",
        ));
    }
    if p.inverters.iter().any(|inv| inv.max_power_w == 0.0) {
        return Err(error(
            "The historical format requires positive inverter power; the available power is zero.",
        ));
    }
    if p.batteries
        .iter()
        .chain(&p.vehicles)
        .any(|s| s.max_charge_power_w == 0.0)
    {
        return Err(error(
            "The historical format requires positive storage charging power; the available power is zero.",
        ));
    }
    if o.plan
        .battery_discharge_limit
        .as_slice()
        .iter()
        .any(|&v| v > 0.0 && v < 1.0)
    {
        return Err(error(
            "The historical binary discharge permission cannot express this power ceiling.",
        ));
    }
    Ok(())
}

pub(crate) fn configured(o: &PlanningOutcome<'_>, compat: Option<&Compatibility>) -> Result<Value> {
    representable(o)?;
    let task = &o.task;
    let p = &task.problem;
    let grid = &task.grid;
    let mut post = response(o, 0, None)?;
    let mut energy = Dict::new();
    let mut running = Dict::new();
    let mut planned = Dict::new();
    let mut missed = Dict::new();
    for (i, id) in task.appliance_ids.iter().enumerate() {
        let times = &task.appliance_inputs.get(i).ok_or_else(invalid)?.model;
        let slots = starts(o, i)?;
        let mut dates = Vec::new();
        if let Some(dt) = &times.pinned_start_datetime {
            dates.push(moment(dt)?)
        }
        for &slot in &slots {
            dates.push(moment(&grid.slot_start(slot)?)?)
        }
        planned.insert(id.clone().into(), Value::List(dates));
        if times.deadline_datetime.is_some() {
            missed.insert(
                id.clone().into(),
                times.deadline_missed(&slots, &grid.start)?.into(),
            );
        }
        energy.insert(
            id.clone().into(),
            floats(&appliance_energy(task, &o.plan, i)?),
        );
        running.insert(
            id.clone().into(),
            Value::List(
                appliance_running(task, &o.plan, i)?
                    .into_iter()
                    .map(Value::from)
                    .collect(),
            ),
        );
    }
    let Some(Value::Dict(result)) = post.get_mut(&"result".into()) else {
        return Err(invalid());
    };
    result.insert("home_appliance_energy_wh".into(), Value::Dict(energy));
    result.insert("home_appliance_running".into(), Value::Dict(running));
    result.insert(
        "feed_in_tariff".into(),
        floats(&o.result.feed_in_tariff_per_wh),
    );
    aliases(result, &RESULTS);
    aliases(result, &[("feed_in_tariff", "Feed_in_tariff")]);
    let mut parameters = parameters::configured_parameters(task, compat)?;
    let first = usize::try_from(grid.first).map_err(|_| invalid())?;
    let missing = numeric_forecasts(&mut parameters, first, first + p.slots())?;
    let limit = p
        .batteries
        .first()
        .filter(|s| s.peak_shaving)
        .and(p.grid.import_limit_w);
    if let Some(value) = limit {
        if !value.is_finite() {
            return Err(Error::new(
                "ValidationError",
                "peak_shaving_threshold_w: Input should be a finite number.",
            ));
        }
        if value < 0.0 {
            return Err(Error::new(
                "ValidationError",
                "peak_shaving_threshold_w: Input should be greater than or equal to 0.",
            ));
        }
    }
    let mut payload = finish(post, parameters, grid.start.n.hour as usize, missing, limit);
    let export = if p.direct_marketing && !task.battery_ids.is_empty() {
        row(&o.plan.battery_export, 0)?
    } else {
        &[]
    };
    payload.insert("controls_start_at_now".into(), true.into());
    payload.insert("battery_grid_export_allowed".into(), flags(export));
    payload.insert("battery_grid_export_factor".into(), floats(export));
    let terminal = field(instance(&o.solution).ok_or_else(invalid)?, "terminal_value");
    payload.insert(
        "terminal_value".into(),
        if matches!(terminal, Value::None) {
            Value::None
        } else {
            json_dump(terminal)?
        },
    );
    payload.insert("start_solution_datetime".into(), moment(&grid.start)?);
    payload.insert("appliance_starts".into(), Value::Dict(planned));
    payload.insert("appliance_deadline_missed".into(), Value::Dict(missed));
    payload.insert("interval_seconds".into(), grid.interval_seconds.into());
    payload.insert(
        "first_slot_fraction".into(),
        grid.first_slot_fraction()?.into(),
    );
    aliases(&mut payload, &CONTROLS);
    Ok(Value::Dict(payload))
}
