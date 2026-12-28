//! Replays the golden cases of `appliancescheduling.py`
//! (`parity/targets/appliancescheduling.py`).
//!
//! `TestSettings` holds the attributes of a settings descriptor and implements
//! [`ApplianceSettings`] as the settings model will: each method returns the attribute of
//! its name, `effective_num_cycles` is `cycle_time_windows.num_cycles()` when the cycle
//! windows are set and `num_cycles` otherwise.

mod dates;
mod ints;

use dates::{
    context, datetime, duration, encode_date, encode_datetime, encode_opt_datetime, int, map,
    plain_window, window,
};
use eos_appliance::appliancehistory::OpenOrders;
use eos_appliance::appliancescheduling::{
    AppliancePlanInput, ApplianceRun, ApplianceSettings, ApplianceTimes, DeadlinePolicy, Error,
    RunSeparation, STALE_RUN_FACTOR, START_GRACE_SECONDS, ScheduleMode, choose_orders,
    daily_run_has_no_room, estimate_daily_load, fitting_order, plan_appliance,
    resample_power_to_slot_energy, windows_allow_run,
};
use eos_appliance::pynum::Int;
use eos_numeric::PyException;
use eos_parity::{Call, Case, Mismatch, Report, Value};
use eos_time::context::with_context;
use eos_time::datetime::{Date, DateClass, DateTime};
use eos_time::error::{Kind, PyError};
use eos_timewindow::configabc::{CycleTimeWindowSequence, TimeWindow, ValueTimeWindow};
use ints::{int_of, int_value, mask_of, mask_value, masks_value};

type Replayed = Result<Value, Error>;

type Entries = Vec<(&'static str, Value)>;

/// The result of `run` and the messages it logs, as the entry `log`.
fn logged<T>(run: impl FnOnce() -> Result<T, Error>) -> Result<(T, (&'static str, Value)), Error> {
    let (result, messages) = eos_log::capture(eos_log::Level::Info, run);
    let log = messages
        .into_iter()
        .map(|entry| {
            Value::List(vec![
                Value::Str(entry.level.name().to_owned()),
                Value::Str(entry.module.to_owned()),
                Value::Str(entry.message),
            ])
        })
        .collect();
    Ok((result?, ("log", Value::List(log))))
}

/// Replays every call of the case `name` in the context of the call.
fn replay(
    name: &str,
    run: impl Fn(&Call) -> Result<Replayed, eos_parity::Error>,
) -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let (ctx, _files) = context(call)?;
        let outcome = with_context(ctx, || run(call))?;
        report.add(compare(call, outcome));
    }
    report.finish();
    Ok(())
}

fn compare(call: &Call, outcome: Replayed) -> Result<(), Mismatch> {
    call.compare_outcome(outcome)
}

// ---------------------------------------------------------------- settings

struct TestSettings {
    device_id: String,
    schedule_mode: ScheduleMode,
    earliest_start_datetime: Option<DateTime>,
    deadline_datetime: Option<DateTime>,
    deadline_policy: DeadlinePolicy,
    num_cycles: Int,
    min_cycle_gap_h: Int,
    time_windows: Option<Vec<TimeWindow>>,
    cycle_time_windows: Option<CycleTimeWindowSequence>,
    load_profile_power_w: Option<Vec<f64>>,
    load_profile_interval_seconds: Option<Int>,
    duration_h: Option<i64>,
    consumption_wh: Option<Int>,
}

impl ApplianceSettings for TestSettings {
    fn device_id(&self) -> &str {
        &self.device_id
    }
    fn schedule_mode(&self) -> ScheduleMode {
        self.schedule_mode
    }
    fn earliest_start_datetime(&self) -> Option<&DateTime> {
        self.earliest_start_datetime.as_ref()
    }
    fn deadline_datetime(&self) -> Option<&DateTime> {
        self.deadline_datetime.as_ref()
    }
    fn deadline_policy(&self) -> DeadlinePolicy {
        self.deadline_policy
    }
    fn effective_num_cycles(&self) -> Result<Int, eos_timewindow::Error> {
        match &self.cycle_time_windows {
            Some(cycles) => Ok(Int::from(cycles.num_cycles()?)),
            None => Ok(self.num_cycles.clone()),
        }
    }
    fn min_cycle_gap_h(&self) -> Int {
        self.min_cycle_gap_h.clone()
    }
    fn time_windows(&self) -> Option<&[TimeWindow]> {
        self.time_windows.as_deref()
    }
    fn cycle_time_windows(&self) -> Option<&[ValueTimeWindow]> {
        self.cycle_time_windows
            .as_ref()
            .map(|cycles| cycles.windows.as_slice())
    }
    fn load_profile_power_w(&self) -> Option<&[f64]> {
        self.load_profile_power_w.as_deref()
    }
    fn load_profile_interval_seconds(&self) -> Option<Int> {
        self.load_profile_interval_seconds.clone()
    }
    fn duration_h(&self) -> Option<i64> {
        self.duration_h
    }
    fn consumption_wh(&self) -> Option<Int> {
        self.consumption_wh.clone()
    }
}

fn f64_list(value: &Value) -> Result<Vec<f64>, eos_parity::Error> {
    value.as_list()?.iter().map(Value::as_f64).collect()
}

fn optional<T>(
    value: &Value,
    read: impl FnOnce(&Value) -> Result<T, eos_parity::Error>,
) -> Result<Option<T>, eos_parity::Error> {
    if value.is_null() {
        Ok(None)
    } else {
        read(value).map(Some)
    }
}

fn settings(desc: &Value) -> Result<TestSettings, eos_parity::Error> {
    let schedule_mode = match desc.get("schedule_mode")?.as_str()? {
        "ONCE" => ScheduleMode::Once,
        "DAILY" => ScheduleMode::Daily,
        other => return Err(dates::err(format!("schedule mode {other}"))),
    };
    let deadline_policy = match desc.get("deadline_policy")?.as_str()? {
        "BEST_EFFORT" => DeadlinePolicy::BestEffort,
        "STRICT" => DeadlinePolicy::Strict,
        other => return Err(dates::err(format!("deadline policy {other}"))),
    };
    Ok(TestSettings {
        device_id: desc.get("device_id")?.as_str()?.to_owned(),
        schedule_mode,
        earliest_start_datetime: optional(desc.get("earliest_start_datetime")?, datetime)?,
        deadline_datetime: optional(desc.get("deadline_datetime")?, datetime)?,
        deadline_policy,
        num_cycles: int_of(desc.get("num_cycles")?)?,
        min_cycle_gap_h: int_of(desc.get("min_cycle_gap_h")?)?,
        time_windows: optional(desc.get("time_windows")?, |v| {
            v.as_list()?.iter().map(plain_window).collect()
        })?,
        cycle_time_windows: optional(desc.get("cycle_time_windows")?, |v| {
            Ok(CycleTimeWindowSequence::new(
                v.as_list()?.iter().map(window).collect::<Result<_, _>>()?,
            ))
        })?,
        load_profile_power_w: optional(desc.get("load_profile_power_w")?, f64_list)?,
        load_profile_interval_seconds: optional(
            desc.get("load_profile_interval_seconds")?,
            int_of,
        )?,
        duration_h: optional(desc.get("duration_h")?, Value::as_i64)?,
        consumption_wh: optional(desc.get("consumption_wh")?, int_of)?,
    })
}

// ---------------------------------------------------------------- encoding

fn ints(values: &[i64]) -> Value {
    Value::list(values.iter().copied())
}

fn floats(values: &[f64]) -> Value {
    Value::list(values.iter().copied())
}

fn opt_date(date: Option<&Date>) -> Value {
    date.map_or(Value::Null, encode_date)
}

fn run(run: &ApplianceRun) -> Value {
    Value::List(vec![
        int_value(&run.cycle),
        opt_date(run.date.as_ref()),
        ints(&run.allowed_starts),
        Value::Bool(run.deadline_relaxed),
    ])
}

fn orders(orders: Option<&OpenOrders>) -> Result<Value, Error> {
    Ok(match orders {
        None => Value::Null,
        Some(o) => map(vec![
            ("num_orders", int_value(&o.num_orders)),
            ("left", int_value(&o.left)),
            ("touched", mask_value(&o.touched)),
            (
                "safe",
                o.safe
                    .as_ref()
                    .map_or(Value::Null, |safe| Value::list(safe.iter().copied())),
            ),
        ]),
    })
}

fn separation(separation: &RunSeparation) -> Value {
    Value::List(vec![
        int_value(&separation.slots),
        int_value(&separation.after_now),
    ])
}

/// The `RunSeparation` of `[slots, after_now]`.
fn separation_of(value: &Value) -> Result<RunSeparation, eos_parity::Error> {
    let parts = value.as_list()?;
    Ok(RunSeparation {
        slots: int_of(&parts[0])?,
        after_now: int_of(&parts[1])?,
    })
}

fn plan_entries<S: ApplianceSettings + ?Sized>(
    planned: &AppliancePlanInput<'_, S>,
) -> Result<Vec<(&'static str, Value)>, Error> {
    Ok(vec![
        ("runs", Value::List(planned.runs.iter().map(run).collect())),
        ("separation", separation(&planned.separation)),
        ("missing_runs", int_value(&planned.missing_runs)),
        ("strict_rule", Value::Bool(planned.strict_rule)),
        ("open_orders", orders(planned.open_orders.as_ref())?),
    ])
}

fn pinned_entries<S: ApplianceSettings + ?Sized>(
    times: &ApplianceTimes<'_, S>,
) -> Result<Vec<(&'static str, Value)>, Error> {
    Ok(vec![
        ("pinned_load", floats(&times.pinned_load)),
        ("pinned_end_slot", int_value(&times.pinned_end_slot)),
        (
            "pinned_start_datetime",
            encode_opt_datetime(times.pinned_start_datetime.as_ref())?,
        ),
        (
            "pinned_end_datetime",
            encode_opt_datetime(times.pinned_end_datetime.as_ref())?,
        ),
        ("pinned_run_date", opt_date(times.pinned_run_date.as_ref())),
        (
            "planning_time",
            encode_opt_datetime(times.planning_time.as_ref())?,
        ),
    ])
}

fn fields<S: ApplianceSettings + ?Sized>(times: &ApplianceTimes<'_, S>) -> Result<Value, Error> {
    Ok(map(vec![
        ("device_id", Value::Str(times.device_id.clone())),
        ("slot_seconds", Value::Float(times.slot_seconds)),
        ("num_cycles", int_value(&times.num_cycles)),
        ("completed_cycles", int_value(&times.completed_cycles)),
        ("min_cycle_gap_h", int_value(&times.min_cycle_gap_h)),
        ("run_energy_wh", floats(&times.run_energy_wh)),
        ("run_slots", int(times.run_slots)),
        ("run_power_w", floats(&times.run_power_w)),
        (
            "run_power_interval_seconds",
            Value::Float(times.run_power_interval_seconds),
        ),
        (
            "run_duration_seconds",
            Value::Float(times.run_duration_seconds),
        ),
        (
            "earliest_start_datetime",
            encode_opt_datetime(times.earliest_start_datetime.as_ref())?,
        ),
        (
            "deadline_datetime",
            encode_opt_datetime(times.deadline_datetime.as_ref())?,
        ),
        (
            "next_cycle_earliest_slot",
            int_value(&times.next_cycle_earliest_slot()?),
        ),
    ]))
}

// ---------------------------------------------------------------- arguments

fn int_list(value: &Value) -> Result<Vec<i64>, eos_parity::Error> {
    value.as_list()?.iter().map(Value::as_i64).collect()
}

fn date(value: &Value) -> Result<Date, eos_parity::Error> {
    let f = dates::fields(value.get("fields")?, 3)?;
    let class = match value.get("class")?.as_str()? {
        "stdlib" => DateClass::Stdlib,
        "pendulum" => DateClass::Pendulum,
        "pydantic" => DateClass::Pydantic,
        other => return Err(dates::err(format!("date class {other}"))),
    };
    let month = u32::try_from(f[1]).map_err(|_| dates::err("month"))?;
    let day = u32::try_from(f[2]).map_err(|_| dates::err("day"))?;
    Ok(Date {
        year: f[0],
        month,
        day,
        class,
    })
}

fn pairs(value: &Value) -> Result<Vec<(f64, f64)>, eos_parity::Error> {
    value
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list()?;
            Ok((pair[0].as_f64()?, pair[1].as_f64()?))
        })
        .collect()
}

fn starts(value: &Value) -> Result<Vec<DateTime>, eos_parity::Error> {
    value.as_list()?.iter().map(datetime).collect()
}

/// `{start: end for start, end in pairs}`: one entry per start, the last end in the place
/// of the first.
fn ends_dict(pairs: Vec<(f64, f64)>) -> Vec<(f64, f64)> {
    let mut out: Vec<(f64, f64)> = Vec::new();
    for (start, end) in pairs {
        match out.iter_mut().find(|(k, _)| *k == start) {
            Some(entry) => entry.1 = end,
            None => out.push((start, end)),
        }
    }
    out
}

/// One step of the case `appliance_times`, its arguments decoded first.
enum Step {
    Fields,
    Separation(DateTime),
    Report(Vec<DateTime>, Vec<(f64, f64)>, Option<f64>),
    Pin(DateTime, DateTime),
    SlotSeconds(f64),
    OrderMask(DateTime, bool),
    OrderMasks(DateTime),
    OpenOrders(DateTime),
    Allowed(DateTime, Int, i64, Option<Int>),
    OpenStart(DateTime, Int, i64, Int),
    RunEnd(i64, DateTime),
    DeadlineMissed(Vec<i64>, DateTime),
    CompletedCyclesOn(Date),
    Plan(DateTime, i64, bool, bool),
}

fn step(value: &Value) -> Result<Step, eos_parity::Error> {
    let items = value.as_list()?;
    let a = |i: usize| -> Result<&Value, eos_parity::Error> {
        items
            .get(i)
            .ok_or_else(|| dates::err(format!("step argument {i}")))
    };
    Ok(match items[0].as_str()? {
        "fields" => Step::Fields,
        "separation" => Step::Separation(datetime(a(1)?)?),
        "report" => Step::Report(
            starts(a(1)?)?,
            pairs(a(2)?)?,
            optional(a(3)?, Value::as_f64)?,
        ),
        "pin" => Step::Pin(datetime(a(1)?)?, datetime(a(2)?)?),
        "slot_seconds" => Step::SlotSeconds(a(1)?.as_f64()?),
        "order_mask" => Step::OrderMask(datetime(a(1)?)?, a(2)?.as_bool()?),
        "order_masks" => Step::OrderMasks(datetime(a(1)?)?),
        "open_orders" => Step::OpenOrders(datetime(a(1)?)?),
        "allowed" => Step::Allowed(
            datetime(a(1)?)?,
            int_of(a(2)?)?,
            a(3)?.as_i64()?,
            optional(a(4)?, int_of)?,
        ),
        "open_start" => Step::OpenStart(
            datetime(a(1)?)?,
            int_of(a(2)?)?,
            a(3)?.as_i64()?,
            int_of(a(4)?)?,
        ),
        "run_end" => Step::RunEnd(a(1)?.as_i64()?, datetime(a(2)?)?),
        "deadline_missed" => Step::DeadlineMissed(int_list(a(1)?)?, datetime(a(2)?)?),
        "completed_cycles_on" => Step::CompletedCyclesOn(date(a(1)?)?),
        "plan" => Step::Plan(
            datetime(a(1)?)?,
            a(2)?.as_i64()?,
            a(3)?.as_bool()?,
            a(4)?.as_bool()?,
        ),
        other => return Err(dates::err(format!("step {other}"))),
    })
}

/// The arguments of `ApplianceTimes(...)` in a call.
struct TimesArgs {
    slot_duration_h: f64,
    total_slots: i64,
    completed_cycles: Int,
    run_started: Option<DateTime>,
    ignore_deadline: bool,
    ignore_gap: bool,
}

fn times_args(call: &Call) -> Result<TimesArgs, eos_parity::Error> {
    Ok(TimesArgs {
        slot_duration_h: call.arg("slot_duration_h")?.as_f64()?,
        total_slots: call.arg("total_slots")?.as_i64()?,
        completed_cycles: int_of(call.arg("completed_cycles")?)?,
        run_started: optional(call.arg("run_started")?, datetime)?,
        ignore_deadline: call.arg("ignore_deadline")?.as_bool()?,
        ignore_gap: call.arg("ignore_gap")?.as_bool()?,
    })
}

/// The results of the steps, then their messages.
fn run_steps(settings: &TestSettings, args: TimesArgs, steps: Vec<Step>) -> Replayed {
    let (mut results, log) = logged(|| step_results(settings, args, steps))?;
    results.push(map(vec![log]));
    Ok(Value::List(results))
}

fn step_results(
    settings: &TestSettings,
    args: TimesArgs,
    steps: Vec<Step>,
) -> Result<Vec<Value>, Error> {
    let mut times = ApplianceTimes::new(
        settings,
        args.slot_duration_h,
        args.total_slots,
        args.completed_cycles,
        args.run_started,
        args.ignore_deadline,
        args.ignore_gap,
    )?;
    let mut out = Vec::new();
    for step in steps {
        out.push(match step {
            Step::Fields => fields(&times)?,
            Step::Separation(slot0) => {
                let distances = times.separation(&slot0)?;
                Value::List(vec![
                    separation(&distances),
                    Value::List(
                        [0, 1, 5]
                            .iter()
                            .map(|&start| int_value(&distances.next_start(start)))
                            .collect(),
                    ),
                ])
            }
            Step::Report(starts, ends, until) => {
                times.reported_starts = starts;
                times.reported_ends = ends_dict(ends);
                times.none_completed_until = until;
                Value::Null
            }
            Step::SlotSeconds(seconds) => {
                times.slot_seconds = seconds;
                Value::Null
            }
            Step::Pin(slot0, observation) => {
                times.pin_run_in_progress(&slot0, &observation)?;
                map(pinned_entries(&times)?)
            }
            Step::OrderMask(start, whole_run) => mask_value(&times.order_mask(&start, whole_run)?),
            Step::OrderMasks(start) => masks_value(&times.order_masks(&start)?),
            Step::OpenOrders(now) => {
                let (known, unknown, possible, left) = times.open_orders(&now)?;
                Value::List(vec![
                    Value::List(known.iter().map(masks_value).collect()),
                    int_value(&unknown),
                    masks_value(&possible),
                    int_value(&left),
                ])
            }
            Step::Allowed(slot0, earliest, end, cycle) => {
                let slots = times.allowed_start_slots(&slot0, &earliest, end, cycle.as_ref())?;
                Value::List(vec![ints(&slots), Value::Bool(times.deadline_relaxed)])
            }
            Step::OpenStart(slot0, earliest, end, cycle) => {
                ints(&times.open_start_slots(&slot0, &earliest, end, &cycle)?)
            }
            Step::RunEnd(slot, slot0) => encode_datetime(&times.run_end_datetime(slot, &slot0)?)?,
            Step::DeadlineMissed(starts, slot0) => {
                Value::Bool(times.deadline_missed(&starts, &slot0)?)
            }
            Step::CompletedCyclesOn(day) => int_value(&times.completed_cycles_on(&day)),
            Step::Plan(slot0, start_slot, allow_missing, strict) => {
                // The plan takes the appliance; it is the last step.
                let planned = plan_appliance(times, &slot0, start_slot, allow_missing, strict)?;
                let mut entries = plan_entries(&planned)?;
                entries.push((
                    "no_room",
                    Value::Bool(daily_run_has_no_room(&planned, &slot0)?),
                ));
                out.push(map(entries));
                return Ok(out);
            }
        });
    }
    Ok(out)
}

/// One appliance of the case `household`.
struct Appliance {
    settings: TestSettings,
    completed_cycles: Int,
    run_started: Option<DateTime>,
    reported_starts: Vec<DateTime>,
    reported_ends: Vec<(f64, f64)>,
    none_completed_until: Option<f64>,
    allow_missing: bool,
}

fn appliance(value: &Value) -> Result<Appliance, eos_parity::Error> {
    Ok(Appliance {
        settings: settings(value.get("settings")?)?,
        completed_cycles: int_of(value.get("completed_cycles")?)?,
        run_started: optional(value.get("run_started")?, datetime)?,
        reported_starts: starts(value.get("reported_starts")?)?,
        reported_ends: pairs(value.get("reported_ends")?)?,
        none_completed_until: optional(value.get("none_completed_until")?, Value::as_f64)?,
        allow_missing: value.get("allow_missing")?.as_bool()?,
    })
}

struct HouseholdArgs {
    slot0: DateTime,
    observation: DateTime,
    slot_duration_h: f64,
    total_slots: i64,
    start_slot: i64,
    tail_slots: i64,
    strict: bool,
}

fn household(appliances: &[Appliance], args: &HouseholdArgs) -> Result<Entries, Error> {
    let origin = &args.slot0;
    let mut plans = Vec::new();
    let mut out = Vec::new();
    for item in appliances {
        let mut times = ApplianceTimes::new(
            &item.settings,
            args.slot_duration_h,
            args.total_slots,
            item.completed_cycles.clone(),
            item.run_started.clone(),
            false,
            false,
        )?;
        times.reported_starts = item.reported_starts.clone();
        times.reported_ends = ends_dict(item.reported_ends.clone());
        times.none_completed_until = item.none_completed_until;
        times.pin_run_in_progress(origin, &args.observation)?;
        let planned = plan_appliance(
            times,
            origin,
            args.start_slot,
            item.allow_missing,
            args.strict,
        )?;
        let mut first_starts = Vec::with_capacity(planned.runs.len());
        for run in &planned.runs {
            // `run.allowed_starts[0]`, an `IndexError` of the tuple without starts.
            match run.allowed_starts.first() {
                Some(&first) => first_starts.push(first),
                None => {
                    return Err(PyError::new(Kind::IndexError, "tuple index out of range").into());
                }
            }
        }
        let mut entries = plan_entries(&planned)?;
        entries.extend(pinned_entries(&planned.model)?);
        entries.push((
            "no_room",
            Value::Bool(daily_run_has_no_room(&planned, origin)?),
        ));
        entries.push((
            "deadline_missed",
            Value::Bool(planned.model.deadline_missed(&first_starts, origin)?),
        ));
        out.push(map(entries));
        plans.push(planned);
    }
    let end = args.total_slots + args.tail_slots;
    let tail = estimate_daily_load(&plans, origin, args.total_slots, end, false)?;
    let whole = estimate_daily_load(&plans, origin, 0, end, true)?;
    let horizon = estimate_daily_load(&plans, origin, 0, args.total_slots, false)?;
    Ok(vec![
        ("appliances", Value::List(out)),
        ("tail", floats(&tail)),
        ("whole", floats(&whole)),
        ("horizon", floats(&horizon)),
    ])
}

fn replay_household(name: &str) -> Result<(), eos_parity::Error> {
    replay(name, |call| {
        let appliances = call
            .arg("appliances")?
            .as_list()?
            .iter()
            .map(appliance)
            .collect::<Result<Vec<_>, _>>()?;
        let args = HouseholdArgs {
            slot0: datetime(call.arg("slot0")?)?,
            observation: datetime(call.arg("observation")?)?,
            slot_duration_h: call.arg("slot_duration_h")?.as_f64()?,
            total_slots: call.arg("total_slots")?.as_i64()?,
            start_slot: call.arg("start_slot")?.as_i64()?,
            tail_slots: call.arg("tail_slots")?.as_i64()?,
            strict: call.arg("strict")?.as_bool()?,
        };
        Ok(
            logged(|| household(&appliances, &args)).map(|(mut entries, log)| {
                entries.push(log);
                map(entries)
            }),
        )
    })
}

// ---------------------------------------------------------------- direct calls

/// The `ApplianceRun` of `[cycle, date, allowed starts, deadline relaxed]`.
fn run_of(value: &Value) -> Result<ApplianceRun, eos_parity::Error> {
    let [cycle, day, starts, relaxed] = value.as_list()? else {
        return Err(dates::err("a run has four items"));
    };
    Ok(ApplianceRun {
        cycle: int_of(cycle)?,
        date: optional(day, date)?,
        allowed_starts: int_list(starts)?,
        deadline_relaxed: relaxed.as_bool()?,
    })
}

fn runs_of(value: &Value) -> Result<Vec<ApplianceRun>, eos_parity::Error> {
    value.as_list()?.iter().map(run_of).collect()
}

/// The `OpenOrders` of the dict that the target's `_orders` writes.
fn orders_of(value: &Value) -> Result<OpenOrders, eos_parity::Error> {
    let safe = optional(value.get("safe")?, |v| {
        v.as_list()?.iter().map(Value::as_bool).collect()
    })?;
    Ok(OpenOrders {
        touched: mask_of(value.get("touched")?)?,
        safe,
        ..OpenOrders::new(
            int_of(value.get("num_orders")?)?,
            int_of(value.get("left")?)?,
        )
    })
}

fn run_list(runs: &[ApplianceRun]) -> Value {
    Value::List(runs.iter().map(run).collect())
}

struct PlanDesc {
    settings: TestSettings,
    slot_duration_h: f64,
    total_slots: i64,
    completed_cycles: Int,
    runs: Vec<ApplianceRun>,
    separation: RunSeparation,
    missing_runs: Int,
    strict_rule: bool,
    open_orders: Option<OpenOrders>,
    run_slots: Option<i64>,
    run_energy_wh: Option<Vec<f64>>,
}

fn plan_desc(value: &Value) -> Result<PlanDesc, eos_parity::Error> {
    Ok(PlanDesc {
        settings: settings(value.get("settings")?)?,
        slot_duration_h: value.get("slot_duration_h")?.as_f64()?,
        total_slots: value.get("total_slots")?.as_i64()?,
        completed_cycles: int_of(value.get("completed_cycles")?)?,
        runs: runs_of(value.get("runs")?)?,
        separation: separation_of(value.get("separation")?)?,
        missing_runs: int_of(value.get("missing_runs")?)?,
        strict_rule: value.get("strict_rule")?.as_bool()?,
        open_orders: optional(value.get("open_orders")?, orders_of)?,
        run_slots: value
            .get("fields")?
            .as_map()?
            .get("run_slots")
            .map(Value::as_i64)
            .transpose()?,
        run_energy_wh: value
            .get("fields")?
            .as_map()?
            .get("run_energy_wh")
            .map(f64_list)
            .transpose()?,
    })
}

fn estimate(
    plans: &[PlanDesc],
    slot0: &DateTime,
    start_slot: i64,
    end_slot: i64,
    skip_planned_days: bool,
) -> Replayed {
    let mut inputs = Vec::with_capacity(plans.len());
    for plan in plans {
        let mut model = ApplianceTimes::new(
            &plan.settings,
            plan.slot_duration_h,
            plan.total_slots,
            plan.completed_cycles.clone(),
            None,
            false,
            false,
        )?;
        if let Some(run_slots) = plan.run_slots {
            model.run_slots = run_slots;
        }
        if let Some(energy) = &plan.run_energy_wh {
            model.run_energy_wh.clone_from(energy);
        }
        inputs.push(AppliancePlanInput {
            model,
            runs: plan.runs.clone(),
            separation: plan.separation.clone(),
            missing_runs: plan.missing_runs.clone(),
            strict_rule: plan.strict_rule,
            open_orders: plan.open_orders.clone(),
        });
    }
    let load = estimate_daily_load(&inputs, slot0, start_slot, end_slot, skip_planned_days)?;
    Ok(floats(&load))
}

// ---------------------------------------------------------------- tests

#[test]
fn constants_match_python() -> Result<(), eos_parity::Error> {
    let case = Case::load("appliance/scheduling/constants")?;
    let mut report = Report::new();
    for call in &case.calls {
        report.add(call.compare_result(map(vec![
            ("STALE_RUN_FACTOR", Value::Float(STALE_RUN_FACTOR)),
            ("START_GRACE_SECONDS", Value::Float(START_GRACE_SECONDS)),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn resample_power_to_slot_energy_matches_python() -> Result<(), eos_parity::Error> {
    let case = Case::load("appliance/scheduling/resample_power_to_slot_energy")?;
    let mut report = Report::new();
    for call in &case.calls {
        let actual = resample_power_to_slot_energy(
            &f64_list(call.arg("power_w")?)?,
            call.arg("input_interval_seconds")?.as_f64()?,
            call.arg("slot_interval_seconds")?.as_f64()?,
        )
        .map(|energy| floats(&energy));
        report.add(compare(call, actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn fitting_order_matches_python() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("appliance/scheduling/fitting_order")?.calls {
        let runs = runs_of(call.arg("runs")?)?;
        let separation = separation_of(call.arg("separation")?)?;
        let earliest = int_of(call.arg("earliest")?)?;
        let outcome = fitting_order(&runs, &separation, &earliest).map(|r| run_list(&r));
        report.add(compare(call, outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn choose_orders_matches_python() -> Result<(), eos_parity::Error> {
    let mut report = Report::new();
    for call in &Case::load("appliance/scheduling/choose_orders")?.calls {
        let runs = runs_of(call.arg("runs")?)?;
        let orders = orders_of(call.arg("orders")?)?;
        let separation = separation_of(call.arg("separation")?)?;
        let planned = mask_of(call.arg("planned")?)?;
        let earliest = int_of(call.arg("earliest")?)?;
        let outcome =
            choose_orders(&runs, &orders, &separation, &planned, &earliest).map(|r| run_list(&r));
        report.add(compare(call, outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn estimate_daily_load_matches_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/estimate_daily_load", |call| {
        let plans = call
            .arg("plans")?
            .as_list()?
            .iter()
            .map(plan_desc)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(estimate(
            &plans,
            &datetime(call.arg("slot0")?)?,
            call.arg("start_slot")?.as_i64()?,
            call.arg("end_slot")?.as_i64()?,
            call.arg("skip_planned_days")?.as_bool()?,
        ))
    })
}

#[test]
fn windows_allow_run_matches_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/windows_allow_run", |call| {
        let windows: Vec<TimeWindow> = call
            .arg("windows")?
            .as_list()?
            .iter()
            .map(plain_window)
            .collect::<Result<_, _>>()?;
        let refs: Vec<&TimeWindow> = windows.iter().collect();
        let start = datetime(call.arg("start")?)?;
        let length = duration(call.arg("duration")?)?;
        let merge = call.arg("merge")?.as_bool()?;
        Ok(windows_allow_run(&refs, &start, &length, merge).map(Value::Bool))
    })
}

#[test]
fn appliance_times_match_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/appliance_times", |call| {
        let settings = settings(call.arg("settings")?)?;
        let args = times_args(call)?;
        let steps = call
            .arg("steps")?
            .as_list()?
            .iter()
            .map(step)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(run_steps(&settings, args, steps))
    })
}

#[test]
fn appliance_times_wide_match_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/appliance_times_wide", |call| {
        let settings = settings(call.arg("settings")?)?;
        let args = times_args(call)?;
        let steps = call
            .arg("steps")?
            .as_list()?
            .iter()
            .map(step)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(run_steps(&settings, args, steps))
    })
}

#[test]
fn appliance_times_from_now_match_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/appliance_times_from_now", |call| {
        let settings = settings(call.arg("settings")?)?;
        let args = times_args(call)?;
        let steps = call
            .arg("steps")?
            .as_list()?
            .iter()
            .map(step)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(run_steps(&settings, args, steps))
    })
}

#[test]
fn appliance_times_review_match_python() -> Result<(), eos_parity::Error> {
    replay("appliance/scheduling/appliance_times_review", |call| {
        let settings = settings(call.arg("settings")?)?;
        let args = times_args(call)?;
        let steps = call
            .arg("steps")?
            .as_list()?
            .iter()
            .map(step)
            .collect::<Result<Vec<_>, _>>()?;
        Ok(run_steps(&settings, args, steps))
    })
}

#[test]
fn household_review_matches_python() -> Result<(), eos_parity::Error> {
    replay_household("appliance/scheduling/household_review")
}

#[test]
fn households_match_python() -> Result<(), eos_parity::Error> {
    replay_household("appliance/scheduling/household")
}

#[test]
fn household_wide_matches_python() -> Result<(), eos_parity::Error> {
    replay_household("appliance/scheduling/household_wide")
}

#[test]
fn household_sweep_matches_python() -> Result<(), eos_parity::Error> {
    replay_household("appliance/scheduling/household_sweep")
}

// ---------------------------------------------------------------- fields of no Python value

/// 2024-01-01 00:00 UTC with month 13: the public fields hold it, no Python value does.
fn month_13() -> DateTime {
    let mut n = eos_time::datetime::Naive::new(2024, 1, 1, 0, 0, 0, 0).expect("a date-time");
    n.month = 13;
    DateTime::new(
        n,
        0,
        Some(eos_time::tz::utc()),
        eos_time::datetime::DtClass::Pendulum,
    )
}

fn plain_settings() -> TestSettings {
    TestSettings {
        device_id: "washer".to_owned(),
        schedule_mode: ScheduleMode::Daily,
        earliest_start_datetime: None,
        deadline_datetime: None,
        deadline_policy: DeadlinePolicy::BestEffort,
        num_cycles: Int::from(1_i64),
        min_cycle_gap_h: Int::zero(),
        time_windows: None,
        cycle_time_windows: None,
        load_profile_power_w: None,
        load_profile_interval_seconds: None,
        duration_h: Some(1),
        consumption_wh: Some(Int::from(1000_i64)),
    }
}

/// The reference cannot hold these values; the port refuses them with
/// `NotImplementedError` instead of indexing its calendar by them.
#[test]
fn fields_no_python_value_has_are_refused() {
    let not_ported = |result: Result<(), Error>| match result {
        Err(e) => assert_eq!(e.class_name(), "NotImplementedError", "{e}"),
        Ok(()) => panic!("expected NotImplementedError"),
    };
    let settings = plain_settings();
    let valid = {
        let mut dt = month_13();
        dt.n.month = 1;
        dt
    };
    not_ported(
        ApplianceTimes::new(
            &settings,
            1.0,
            8,
            Int::zero(),
            Some(month_13()),
            false,
            false,
        )
        .map(|_| ()),
    );
    let mut times =
        ApplianceTimes::new(&settings, 1.0, 8, Int::zero(), None, false, false).expect("times");
    not_ported(times.pin_run_in_progress(&month_13(), &valid));
    not_ported(times.pin_run_in_progress(&valid, &month_13()));
    not_ported(times.order_mask(&month_13(), true).map(|_| ()));
    not_ported(times.order_masks(&month_13()).map(|_| ()));
    not_ported(times.open_orders(&month_13()).map(|_| ()));
    not_ported(
        times
            .allowed_start_slots(&month_13(), &Int::zero(), 8, Some(&Int::zero()))
            .map(|_| ()),
    );
    not_ported(
        times
            .open_start_slots(&month_13(), &Int::zero(), 8, &Int::zero())
            .map(|_| ()),
    );
    not_ported(times.run_end_datetime(0, &month_13()).map(|_| ()));
    let one_hour = eos_time::duration::Duration::from_seconds(eos_time::timedelta::Num::Int(3600))
        .expect("a duration");
    not_ported(windows_allow_run(&[], &month_13(), &one_hour, false).map(|_| ()));
    times.reported_starts = vec![month_13()];
    not_ported(times.open_orders(&valid).map(|_| ()));
    times.reported_starts = Vec::new();
    times.planning_time = Some(month_13());
    not_ported(times.run_end_datetime(0, &valid).map(|_| ()));
    times.planning_time = None;
    let fresh =
        ApplianceTimes::new(&settings, 1.0, 8, Int::zero(), None, false, false).expect("times");
    not_ported(plan_appliance(fresh, &month_13(), 0, true, false).map(|_| ()));
    not_ported(estimate_daily_load::<TestSettings>(&[], &month_13(), 0, 8, false).map(|_| ()));
}

// ---------------------------------------------------------------- a reference that does not return

/// A run of 2 h and 1000 Wh started at the slot origin and observed there, on 14 slots of
/// 1/7 h (514.2857142857142 s): the reference pins it for ever. At 4628.5714285714275 s,
/// the end of slot 8, `segment_start // slot_seconds` gives 8 again, so the part ends where
/// it starts and the segment start never moves (`stall.py` of the review, stopped after
/// 4 s). The port raises `DoesNotReturn` at the first part that ends where it starts; this
/// is no recording of Python, which gives no result.
#[test]
fn pinning_that_never_ends_does_not_return() {
    let settings = TestSettings {
        duration_h: Some(2),
        ..plain_settings()
    };
    let zero = {
        let mut dt = month_13();
        dt.n.month = 1;
        dt
    };
    let mut times = ApplianceTimes::new(
        &settings,
        1.0 / 7.0,
        14,
        Int::zero(),
        Some(zero.clone()),
        false,
        false,
    )
    .expect("times");
    match times.pin_run_in_progress(&zero, &zero) {
        Err(e) => {
            assert_eq!(e.class_name(), "DoesNotReturn", "{e}");
            assert!(
                e.to_string()
                    .contains("the part of slot 8 that starts at 4628.5714285714275 s ends there"),
                "{e}"
            );
        }
        Ok(()) => panic!("expected DoesNotReturn, the reference loops for ever"),
    }
}

// ---------------------------------------------------------------- memory of the machine

/// A profile of one value over 2**33 slots: `np.zeros(2**33)` takes 2**36 bytes, which
/// the reference gets or not depending on the memory of its machine (a validated
/// `load_profile_interval_seconds` has no upper bound). The port refuses it before any
/// allocation with its typed `MemoryError`, as `CYCLE_BOUND` and `safe_choices`; the
/// test states the size and allocates nothing.
#[test]
fn a_profile_beyond_the_memory_bound_is_a_memory_error() {
    match resample_power_to_slot_energy(&[1.0], 8_589_934_592.0, 1.0) {
        Err(e) => {
            assert_eq!(e.class_name(), "MemoryError", "{e}");
            assert!(e.to_string().contains("(8589934592,)"), "{e}");
        }
        Ok(_) => panic!("expected the MemoryError of the port"),
    }
}
