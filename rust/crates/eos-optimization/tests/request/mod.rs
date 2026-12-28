//! Replays optimizationrequest.py with the planner's setup and outcome readers.
use super::{
    Call, Case, Error, OptResult, PlanningRun, PlanningTask, PlanningWarning, Report, Search,
    StepClock, TimeGrid, Value, context, datetime, floats, grid, outcome_value, run_planning,
    strings, task, with_context, with_counted_uuids,
};
use eos_appliance::appliancescheduling::{
    ApplianceSettings, ApplianceTimes, DeadlinePolicy, ScheduleMode, plan_appliance,
};
use eos_appliance::pynum::Int;
use eos_optimization::forecast::{PredictionSource, RawSeries};
use eos_optimization::request::{
    PenaltyValue, RequestSettings, RuntimeForecasts, SearchEffort, forecasts, planning_task,
};
use eos_optimization::requestdevices::{
    BatterySearchSettings, ElectricDevices, pooled_charge_rates,
};
use eos_time::datetime::DateTime;
use eos_timewindow::configabc::{TimeWindow, ValueTimeWindow};

struct Appliance {
    id: String,
    daily: bool,
    deadline: Option<DateTime>,
    strict: bool,
    cycles: i64,
    gap: i64,
    hours: i64,
    wh: i64,
}

impl ApplianceSettings for Appliance {
    fn device_id(&self) -> &str {
        &self.id
    }
    fn schedule_mode(&self) -> ScheduleMode {
        if self.daily {
            ScheduleMode::Daily
        } else {
            ScheduleMode::Once
        }
    }
    fn earliest_start_datetime(&self) -> Option<&DateTime> {
        None
    }
    fn deadline_datetime(&self) -> Option<&DateTime> {
        self.deadline.as_ref()
    }
    fn deadline_policy(&self) -> DeadlinePolicy {
        if self.strict {
            DeadlinePolicy::Strict
        } else {
            DeadlinePolicy::BestEffort
        }
    }
    fn effective_num_cycles(&self) -> Result<Int, eos_timewindow::Error> {
        Ok(self.cycles.into())
    }
    fn min_cycle_gap_h(&self) -> Int {
        self.gap.into()
    }
    fn time_windows(&self) -> Option<&[TimeWindow]> {
        None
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
        Some(self.hours)
    }
    fn consumption_wh(&self) -> Option<Int> {
        Some(self.wh.into())
    }
}

fn appliance(desc: &Value) -> Result<Appliance, Error> {
    let d = desc.get("settings")?;
    let int = |name| d.get(name)?.as_i64();
    Ok(Appliance {
        id: d.get("device_id")?.as_str()?.into(),
        daily: d.get("schedule_mode")?.as_str()? == "DAILY",
        deadline: match d.get("deadline_datetime")? {
            Value::Null => None,
            v => Some(datetime(v)?),
        },
        strict: d.get("deadline_policy")?.as_str()? == "STRICT",
        cycles: int("num_cycles")?,
        gap: int("min_cycle_gap_h")?,
        hours: int("duration_h")?,
        wh: int("consumption_wh")?,
    })
}

fn opt(values: &Value) -> Result<Option<Vec<f64>>, Error> {
    if values.is_null() {
        Ok(None)
    } else {
        Ok(Some(floats(values)?))
    }
}
fn settings(v: &Value) -> Result<RequestSettings, Error> {
    let mut penalties = vec![];
    for (key, value) in v.get("penalties")?.as_map()?.iter() {
        penalties.push((
            key.clone(),
            match value {
                Value::Int(i) => PenaltyValue::Int((*i).into()),
                Value::Float(x) => PenaltyValue::Float(*x),
                x => PenaltyValue::Str(x.as_str()?.into()),
            },
        ));
    }
    Ok(RequestSettings {
        planning_block: match v.get("planning_block")? {
            Value::Null => None,
            s => Some(s.as_str()?.into()),
        },
        terminal_value_mode: v.get("terminal_value_mode")?.as_str()?.into(),
        terminal_value_euro_per_kwh: v.get("terminal_value_euro_per_kwh")?.as_f64()?,
        terminal_value_window_hours: v.get("terminal_value_window_hours")?.as_i64()?,
        penalties,
        effort: match v.get("effort")?.as_str()? {
            "LOW" => SearchEffort::Low,
            "HIGH" => SearchEffort::High,
            _ => SearchEffort::Normal,
        },
        time_budget_seconds: v.get("time_budget_seconds")?.as_optional_f64()?,
        import_limit_w: v.get("import_limit_w")?.as_optional_f64()?,
        export_limit_w: v.get("export_limit_w")?.as_optional_f64()?,
        import_limit_penalty_eur_per_kwh: v.get("import_limit_penalty_eur_per_kwh")?.as_f64()?,
        direct_marketing_enabled: v.get("direct_marketing_enabled")?.as_bool()?,
        feed_in_tariff_provider: false,
    })
}
fn warnings(values: &Value) -> Result<Vec<PlanningWarning>, Error> {
    values
        .as_list()?
        .iter()
        .map(|w| {
            Ok(PlanningWarning::new(
                w.get("code")?.as_str()?,
                w.get("message")?.as_str()?,
                strings(w.get("devices")?)?,
            ))
        })
        .collect()
}
fn list(v: &[f64]) -> Value {
    Value::list(v.iter().copied())
}
fn number(v: Option<f64>) -> Value {
    v.map_or(Value::Null, Value::Float)
}
fn names(v: &[String]) -> Value {
    Value::list(v.iter().cloned())
}
fn sizes(v: &[usize]) -> Value {
    Value::list(v.iter().map(|&x| x as i64))
}
fn warning_values(warnings: &[PlanningWarning]) -> Value {
    Value::list(warnings.iter().map(|w| {
        Value::map([
            ("code", w.code.clone().into()),
            ("message", w.message.clone().into()),
            ("devices", names(&w.devices)),
        ])
    }))
}
fn task_value(t: &PlanningTask<'_>) -> Value {
    let p = &t.problem;
    let s = &t.search;
    let o = &t.objective;
    let term = &o.terminal_value;
    let levels = |v: &[Vec<f64>]| Value::list(v.iter().map(|row| list(row)));
    let optional = |v: &Option<Vec<f64>>| v.as_deref().map_or(Value::Null, list);
    Value::map([
        (
            "problem",
            Value::map([
                ("slot_duration_h", p.slot_duration_h.into()),
                ("pv_wh", list(&p.pv_wh)),
                ("load_wh", list(&p.load_wh)),
                ("import_price_per_wh", list(&p.import_price_per_wh)),
                ("feed_in_tariff_per_wh", list(&p.feed_in_tariff_per_wh)),
                ("first_slot_fraction", p.first_slot_fraction.into()),
                ("direct_marketing", p.direct_marketing.into()),
                (
                    "grid",
                    Value::list([number(p.grid.import_limit_w), number(p.grid.export_limit_w)]),
                ),
                ("appliance_cycles", sizes(&p.appliance_cycles)),
                ("tail_pv_wh", list(&p.tail_pv_wh)),
                ("tail_load_wh", list(&p.tail_load_wh)),
                (
                    "tail_import_price_per_wh",
                    list(&p.tail_import_price_per_wh),
                ),
                (
                    "tail_feed_in_tariff_per_wh",
                    list(&p.tail_feed_in_tariff_per_wh),
                ),
                (
                    "devices",
                    sizes(&[
                        p.batteries.len(),
                        p.vehicles.len(),
                        p.inverters.len(),
                        p.appliances.len(),
                        p.thermal.len(),
                    ]),
                ),
                (
                    "initial_soc",
                    Value::list(p.batteries.iter().map(|b| b.initial_soc_pct)),
                ),
                ("load_margin_wh", list(&p.load_margin_wh)),
            ]),
        ),
        (
            "search",
            Value::map([
                (
                    "battery_discharge_levels",
                    levels(&s.battery_discharge_levels),
                ),
                ("battery_export_levels", levels(&s.battery_export_levels)),
                (
                    "battery_pv_switchable",
                    Value::list(s.battery_pv_switchable.clone()),
                ),
                (
                    "battery_pv_limitable",
                    Value::list(s.battery_pv_limitable.clone()),
                ),
                ("dp_transitions", s.dp_transitions.into()),
                ("max_passes", s.max_passes.into()),
                ("time_budget_s", number(s.time_budget_s)),
            ]),
        ),
        (
            "objective",
            Value::map([
                ("mode", term.mode.clone().into()),
                ("fixed_price_per_wh", term.fixed_price_per_wh.into()),
                ("lookahead", term.lookahead.into()),
                ("window_slots", term.window_slots.into()),
                ("tail_charge_rates", list(&term.tail_charge_rates)),
                ("tail_discharge_limit", term.tail_discharge_limit.into()),
                ("tail_export_rates", list(&term.tail_export_rates)),
                (
                    "tail_pv_charge_switchable",
                    term.tail_pv_charge_switchable.into(),
                ),
                (
                    "appliance_estimate_window_wh",
                    optional(&term.appliance_estimate_window_wh),
                ),
                (
                    "appliance_estimate_tail_wh",
                    optional(&term.appliance_estimate_tail_wh),
                ),
                (
                    "penalties",
                    list(&[
                        o.vehicle_miss_eur_per_pct,
                        o.full_charge_miss_eur_per_pct,
                        o.reserve_miss_eur_per_pct_h,
                        o.ac_break_even_factor,
                        o.import_limit_eur_per_kwh,
                    ]),
                ),
                (
                    "thermal",
                    list(&[
                        o.thermal.comfort_eur_per_kh,
                        o.thermal.protection_eur_per_kh,
                        o.thermal.terminal_scale,
                    ]),
                ),
                (
                    "targets",
                    sizes(&[
                        o.vehicle_targets.len(),
                        o.full_charge_targets.len(),
                        o.reserve_targets.len(),
                    ]),
                ),
            ]),
        ),
        (
            "space",
            Value::list(t.space.appliances.iter().map(|a| {
                Value::list([
                    Value::list(a.allowed_starts.iter().cloned().map(Value::list)),
                    a.min_gap_slots.into(),
                    a.first_gap_slots.map_or(Value::Null, Value::Int),
                ])
            })),
        ),
        ("pinned", Value::list(t.appliance_pinned_end_slots.clone())),
        (
            "ids",
            Value::list([
                names(&t.battery_ids),
                names(&t.vehicle_ids),
                names(&t.inverter_ids),
                names(&t.appliance_ids),
            ]),
        ),
        ("warnings", warning_values(&t.warnings)),
    ])
}

fn replay_task(search: &mut Search, call: &Call) -> Result<OptResult<Value>, Error> {
    let mut base = task(search, call, &Value::Null)?;
    let v = call.arg("devices")?;
    let config = settings(call.arg("settings")?)?;
    let p = base.problem;
    let o = base.objective;
    let mut d = ElectricDevices {
        batteries: p.batteries.clone(),
        battery_ids: base.battery_ids,
        vehicles: p.vehicles.clone(),
        vehicle_ids: base.vehicle_ids,
        inverters: p.inverters.clone(),
        inverter_ids: base.inverter_ids,
        full_charge_targets: o.full_charge_targets,
        vehicle_targets: o.vehicle_targets,
        reserve_targets: o.reserve_targets,
        warnings: warnings(v.get("warnings")?)?,
        ..ElectricDevices::default()
    };
    if let Some(soc) = v.get("soc")?.as_optional_f64()? {
        d.batteries[0].initial_soc_pct = soc;
    }
    if let Value::List(own) = v.get("charge_rates")? {
        for (unit, rates) in d.batteries.iter_mut().zip(own) {
            unit.charge_rates = floats(rates)?;
        }
    }
    d.charge_rates = pooled_charge_rates(&d.batteries);
    if let Some(margin) = opt(v.get("load_margin_wh")?)? {
        d.load_margin_wh = margin;
    }
    for b in v.get("battery_settings")?.as_list()? {
        d.battery_settings.push(BatterySearchSettings {
            discharge_rates: opt(b.get("discharge_rates")?)?,
            grid_export_rates: opt(b.get("grid_export_rates")?)?,
            adapter_supports_discharge_limit: b
                .get("adapter_supports_discharge_limit")?
                .as_bool()?,
            pv_charge_switchable: b.get("pv_charge_switchable")?.as_bool()?,
            adapter_supports_pv_charge_limit: b
                .get("adapter_supports_pv_charge_limit")?
                .as_bool()?,
        });
    }
    let appliances;
    match v.get("appliances")? {
        Value::Null => {
            d.appliances = p.appliances.clone();
            d.appliance_ids = base.appliance_ids;
        }
        a => {
            appliances = a
                .as_list()?
                .iter()
                .map(appliance)
                .collect::<Result<Vec<_>, _>>()?;
            for (item, desc) in appliances.iter().zip(a.as_list()?) {
                let times = ApplianceTimes::new(
                    item as &dyn ApplianceSettings,
                    base.grid.slot_duration_h(),
                    base.grid.control_slots,
                    desc.get("completed_cycles")?.as_i64()?.into(),
                    match desc.get("run_started")? {
                        Value::Null => None,
                        started => Some(datetime(started)?),
                    },
                    false,
                    false,
                );
                let planned = times.and_then(|mut t| {
                    t.pin_run_in_progress(&base.grid.start, &base.grid.observation)?;
                    plan_appliance(t, &base.grid.start, 0, true, false)
                });
                match planned {
                    Ok(input) => d.add_appliance(item.id.clone(), input),
                    Err(e) => return Ok(Err(e.into())),
                }
            }
        }
    }
    for (info, spec) in base.thermal.iter_mut().zip(call.arg("thermal")?.as_list()?) {
        if let Some(v) = spec.as_map()?.get("comfort_eur_per_kh") {
            info.comfort_eur_per_kh = v.as_f64()?;
        }
        if let Some(v) = spec.as_map()?.get("protection_eur_per_kh") {
            info.protection_eur_per_kh = v.as_f64()?;
        }
    }
    for key in ["truncate", "nan"] {
        if let Value::List(pair) = v.get(key)? {
            let series = match pair[0].as_str()? {
                "pv_wh" => &mut base.forecasts.pv_wh,
                "load_wh" => &mut base.forecasts.load_wh,
                _ => &mut base.forecasts.price_per_wh,
            };
            let index = pair[1].as_usize()?;
            if key == "truncate" {
                series.truncate(index);
            } else {
                series[index] = f64::NAN;
            }
        }
    }
    let task = match planning_task(
        base.grid,
        base.forecasts,
        d,
        base.thermal,
        warnings(v.get("forecast_warnings")?)?,
        warnings(call.arg("thermal_warnings")?)?,
        &config,
    ) {
        Ok(t) => t,
        Err(e) => return Ok(Err(e)),
    };
    let mut result = task_value(&task);
    if call.arg("run")?.as_bool()? {
        let mut clock = StepClock::new(0.0, 0.001);
        let output = run_planning(
            task,
            PlanningRun {
                previous: None,
                changed_devices: &[],
                plan_ttl_seconds: 1800,
                clock: Some(&mut clock),
            },
        );
        let outcome = match output {
            Ok(o) => outcome_value(&o)?,
            Err(e) => Err(e),
        };
        match outcome {
            Ok(v) => {
                if let Value::Map(m) = &mut result {
                    m.insert("outcome", v);
                }
            }
            Err(e) => return Ok(Err(e)),
        }
    }
    Ok(Ok(result))
}

struct Provider {
    origin: i64,
    step: i64,
    series: Vec<(String, Vec<Option<f64>>)>,
    error: Option<String>,
    updates: i64,
}
impl PredictionSource for Provider {
    fn update_data(&mut self) -> OptResult<()> {
        self.updates += 1;
        match &self.error {
            Some(message) => Err(eos_optimization::Error::new(
                "RuntimeError",
                message.clone(),
            )),
            None => Ok(()),
        }
    }
    fn key_to_raw_series(&mut self, key: &str) -> OptResult<Option<RawSeries>> {
        let Some((_, v)) = self.series.iter().find(|(k, _)| k == key) else {
            return Ok(None);
        };
        Ok(Some(RawSeries {
            records: v
                .iter()
                .enumerate()
                .filter_map(|(i, x)| {
                    x.map(|x| ((self.origin + i as i64 * self.step) * 1_000_000_000, x))
                })
                .collect(),
        }))
    }
}
fn replay_forecasts(call: &Call) -> Result<OptResult<Value>, Error> {
    let g: TimeGrid = grid(call.arg("grid")?)?;
    let v = call.arg("supplied")?;
    let runtime = RuntimeForecasts {
        pv_forecast_wh: opt(v.get("pv_forecast_wh")?)?,
        total_load: opt(v.get("total_load")?)?,
        electricity_price_per_wh: opt(v.get("electricity_price_per_wh")?)?,
        feed_in_tariff_per_wh: opt(v.get("feed_in_tariff_per_wh")?)?,
    };
    let mut provider = Provider {
        origin: g.origin.timestamp().map_err(super::py)? as i64,
        step: g.interval_seconds,
        series: vec![],
        error: match call.arg("update_error")? {
            Value::Null => None,
            message => Some(message.as_str()?.to_owned()),
        },
        updates: 0,
    };
    for (key, values) in call.arg("series")?.as_map()?.iter() {
        let held = values
            .as_list()?
            .iter()
            .map(Value::as_optional_f64)
            .collect::<Result<Vec<_>, _>>()?;
        provider.series.push((key.clone(), held));
    }
    // The log is not compared: the message of a missing feed-in tariff provider is logged
    // once per process (`without_remuneration_warns_once` of the crate checks it).
    let mut log = Vec::new();
    let read = forecasts(
        &g,
        &mut provider,
        &runtime,
        call.arg("predictions_updated")?.as_bool()?,
        !call.arg("provider")?.is_null(),
        &mut log,
    );
    Ok(match read {
        Ok((f, found)) => Ok(Value::map([
            ("pv_wh", list(&f.pv_wh)),
            ("load_wh", list(&f.load_wh)),
            ("price_per_wh", list(&f.price_per_wh)),
            ("tariff_per_wh", list(&f.tariff_per_wh)),
            ("control_slots", Value::Int(f.control_slots as i64)),
            ("tail_limited_by", names(&f.tail_limited_by)),
            ("updates", provider.updates.into()),
            ("warnings", warning_values(&found)),
        ])),
        Err(error) => match error.coverage {
            Some(coverage) => {
                let control = coverage.control;
                Ok(Value::map([
                    (
                        "error",
                        Value::list([
                            Value::from(error.class),
                            Value::from(error.message.as_str()),
                        ]),
                    ),
                    (
                        "control",
                        Value::map([
                            ("requested_slots", Value::Int(control.requested_slots)),
                            ("pv", Value::Int(control.pv)),
                            ("load", Value::Int(control.load)),
                            ("import_price", Value::Int(control.import_price)),
                            ("feed_in_tariff", Value::Int(control.feed_in_tariff)),
                        ]),
                    ),
                    ("updates", provider.updates.into()),
                ]))
            }
            None => Err(error),
        },
    })
}

#[test]
fn pooled_charge_rates_cases() -> Result<(), Error> {
    let mut search = Search::load()?;
    let unit = search.problem("small")?.batteries[0].clone();
    let mut report = Report::new();
    for call in &Case::load("optimization/request/pooled_charge_rates")?.calls {
        let powers = floats(call.arg("powers_w")?)?;
        let batteries: Vec<_> = powers
            .iter()
            .zip(call.arg("rates")?.as_list()?)
            .map(|(&power, rates)| {
                let mut battery = unit.clone();
                battery.max_charge_power_w = power;
                battery.charge_rates = floats(rates)?;
                Ok(battery)
            })
            .collect::<Result<_, Error>>()?;
        report.add(call.compare_result(list(&pooled_charge_rates(&batteries))));
    }
    report.finish();
    Ok(())
}

#[test]
fn request_cases() -> Result<(), Error> {
    let mut search = Search::load()?;
    let mut report = Report::new();
    for (file, run) in [
        ("optimization/request/forecasts", false),
        ("optimization/request/planning_task", true),
    ] {
        for call in &Case::load(file)?.calls {
            let _ = call.aliases();
            let (ctx, _files) = context(call)?;
            let result = with_context(ctx, || {
                with_counted_uuids(|| {
                    if run {
                        replay_task(&mut search, call)
                    } else {
                        replay_forecasts(call)
                    }
                })
            })?;
            report.add(call.compare_outcome(result));
        }
    }
    report.finish();
    Ok(())
}
mod devices;
