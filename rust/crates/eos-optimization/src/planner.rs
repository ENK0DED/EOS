//! One planning run: search from the last plan or from scratch, then all
//! representations. Port of `optimization/planner.py`.
//!
//! A previous plan ([`WarmStart`]) is moved by the elapsed slots and improved; devices an
//! event concerns (`changed_devices`) are planned first. A plan that violates the allowed
//! control values is an error with the cause; the heat plan of a thermal device never
//! cancels a run (see `hold_valid_heat`).
//!
//! The search reads a clock (`time.perf_counter()` of the reference) and runs its starts
//! in threads there; here it reads the clock it is given and searches the starts one after
//! the other, so a run without a time budget gives the plan of the reference.

use eos_kernel::Plan;
use eos_kernel::simulate::{SimulationResult, simulate};
use eos_models::thermal::clip_heat_plan;
use eos_numeric::pyfmt::float_fixed;
use eos_objective::objective::Objective;
use eos_pydantic::value::Value;
use eos_search::checks::check_plan;
use eos_search::search::{Clock, DeviceRef, DeviceSearch, SearchResult, Tally};
use eos_search::warmstart::shift_plan;
use eos_time::datetime::DateTime;

use crate::error::{Error, Result};
use crate::grid::seconds_between;
use crate::solution::{
    OutcomeParts, PlanningOutcome, Statistics, build_outcome, check_output_names, column, item,
    row, row_mut, terminal_value_of,
};
use crate::task::{PlanningTask, PlanningWarning};

/// The module of the reference that logs the messages of this file.
const MODULE: &str = "optimization.planner";

/// `request/devices.py:APPLIANCE_COUNT_INVALID`.
pub const APPLIANCE_COUNT_INVALID: &str = "appliance_count_invalid";
/// `request/devices.py:APPLIANCE_NOT_PLANNED`.
pub const APPLIANCE_NOT_PLANNED: &str = "appliance_not_planned";
/// `request/thermal.py:THERMAL_HEAT_PLAN_FAILED`.
pub const THERMAL_HEAT_PLAN_FAILED: &str = "thermal_heat_plan_failed";
/// `request/thermal.py:THERMAL_NOT_PLANNED`.
pub const THERMAL_NOT_PLANNED: &str = "thermal_not_planned";
/// `request/thermal.py:THERMAL_PROTECTION_VIOLATED`.
pub const THERMAL_PROTECTION_VIOLATED: &str = "thermal_protection_violated";

/// `signature_of`: what a plan must match to be reused.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Signature {
    /// `battery_ids`.
    pub battery_ids: Vec<String>,
    /// `vehicle_ids`.
    pub vehicle_ids: Vec<String>,
    /// `appliance_ids`.
    pub appliance_ids: Vec<String>,
    /// The source ids of the thermal devices.
    pub thermal_ids: Vec<String>,
    /// `problem.slots`.
    pub slots: usize,
    /// `grid.interval_seconds`.
    pub interval_seconds: i64,
}

/// `WarmStart`: the plan of the last run, kept to start the next one from.
#[derive(Debug, Clone)]
pub struct WarmStart {
    /// `plan`.
    pub plan: Plan,
    /// `start`: start of its slot 0.
    pub start: DateTime,
    /// `interval_seconds`.
    pub interval_seconds: i64,
    /// `signature`.
    pub signature: Signature,
}

/// `signature_of(task)`.
#[must_use]
pub fn signature_of(task: &PlanningTask<'_>) -> Signature {
    Signature {
        battery_ids: task.battery_ids.clone(),
        vehicle_ids: task.vehicle_ids.clone(),
        appliance_ids: task.appliance_ids.clone(),
        thermal_ids: task
            .thermal
            .iter()
            .map(|info| info.source_id.clone())
            .collect(),
        slots: task.problem.slots(),
        interval_seconds: task.grid.interval_seconds,
    }
}

/// `warm_start_of(task, plan)`: the warm start the next run can use.
#[must_use]
pub fn warm_start_of(task: &PlanningTask<'_>, plan: &Plan) -> WarmStart {
    WarmStart {
        plan: plan.copy(),
        start: task.grid.start.clone(),
        interval_seconds: task.grid.interval_seconds,
        signature: signature_of(task),
    }
}

/// `repr()` of a sorted list of str.
fn sorted_repr(names: &[&str]) -> String {
    let mut sorted: Vec<&str> = names.to_vec();
    sorted.sort_unstable();
    Value::List(sorted.into_iter().map(Value::from).collect()).repr()
}

/// `devices_of(task, ids)`: the search references of device ids; a device the task left
/// out (warnings `thermal_not_planned`, `appliance_not_planned`,
/// `appliance_count_invalid`) is dropped.
///
/// # Errors
///
/// `ValueError` for an id that is no planned device.
pub fn devices_of(task: &PlanningTask<'_>, ids: &[String]) -> Result<Vec<DeviceRef>> {
    let thermal_ids: Vec<String> = task
        .thermal
        .iter()
        .map(|info| info.source_id.clone())
        .collect();
    // `known[name] = ...`: a later device of the same id wins, at the place of the first.
    let mut known: Vec<(&str, DeviceRef)> = Vec::new();
    for (kind, names) in [
        ("battery", &task.battery_ids),
        ("vehicle", &task.vehicle_ids),
        ("appliance", &task.appliance_ids),
        ("thermal", &thermal_ids),
    ] {
        for (index, name) in names.iter().enumerate() {
            let reference = DeviceRef::new(kind, index);
            match known.iter_mut().find(|(key, _)| *key == name.as_str()) {
                Some(entry) => entry.1 = reference,
                None => known.push((name.as_str(), reference)),
            }
        }
    }
    let lookup = |name: &str| {
        known
            .iter()
            .find(|(key, _)| *key == name)
            .map(|(_, r)| r.clone())
    };
    let left_out: Vec<&str> = task
        .warnings
        .iter()
        .filter(|w| {
            [
                THERMAL_NOT_PLANNED,
                APPLIANCE_NOT_PLANNED,
                APPLIANCE_COUNT_INVALID,
            ]
            .contains(&w.code.as_str())
        })
        .flat_map(|w| w.devices.iter().map(String::as_str))
        .collect();
    let ids: Vec<&str> = ids
        .iter()
        .map(String::as_str)
        .filter(|name| lookup(name).is_some() || !left_out.contains(name))
        .collect();
    let unknown: Vec<&str> = ids
        .iter()
        .copied()
        .filter(|name| lookup(name).is_none())
        .collect();
    if !unknown.is_empty() {
        let names: Vec<&str> = known.iter().map(|(key, _)| *key).collect();
        return Err(Error::rejection(format!(
            "Unknown devices in changed_devices: {}; planned devices are {}.",
            sorted_repr(&unknown),
            sorted_repr(&names)
        )));
    }
    // `dict.fromkeys(ids)`: each id once, at its first place.
    let mut seen: Vec<&str> = Vec::new();
    let mut references = Vec::new();
    for name in ids {
        if !seen.contains(&name) {
            seen.push(name);
            references.extend(lookup(name));
        }
    }
    Ok(references)
}

/// `shifted_start(task, previous)`: the previous plan moved to the slot grid of the task,
/// `None` when it cannot be used. The log messages of the reference are not ported.
///
/// # Errors
///
/// Those of the date-times and of [`shift_plan`].
pub fn shifted_start(
    task: &PlanningTask<'_>,
    previous: Option<&WarmStart>,
) -> Result<Option<Plan>> {
    let Some(previous) = previous else {
        return Ok(None);
    };
    if previous.signature != signature_of(task) {
        eos_log::info!(
            MODULE,
            "Warm start ignored: the devices, horizon or slot duration changed."
        );
        return Ok(None);
    }
    let elapsed = seconds_between(&task.grid.start, &previous.start)?;
    if elapsed < 0.0 {
        eos_log::warning!(
            MODULE,
            "Warm start ignored: it starts after this run ({}).",
            previous.start.str().map_err(|e| Error::of(&e))?
        );
        return Ok(None);
    }
    let shift = eos_numeric::py::floor_div(elapsed, task.grid.interval_seconds as f64)
        .map_err(|e| Error::of(&e))?;
    let Some(shift) = eos_numeric::py::int(shift) else {
        return Err(Error::undefined("a shift beyond 64 bits"));
    };
    if shift >= task.problem.slots() as i64 {
        eos_log::info!(
            MODULE,
            "Warm start ignored: all {} slots have elapsed.",
            task.problem.slots()
        );
        return Ok(None);
    }
    Ok(Some(shift_plan(
        &task.problem,
        &previous.plan,
        shift,
        Some(&task.space),
        Some(&task.search),
    )?))
}

/// The arguments of [`run_planning`] besides the task.
pub struct PlanningRun<'r> {
    /// `previous`: the plan of the last run.
    pub previous: Option<&'r WarmStart>,
    /// `changed_devices`: ids of devices an event concerns; they are planned first.
    pub changed_devices: &'r [String],
    /// `plan_ttl_seconds`: lease of the thermal plans \[s\] (1800 in the reference).
    pub plan_ttl_seconds: i64,
    /// The clock the search reads (`time.perf_counter()`); `None` for the real clock.
    pub clock: Option<&'r mut dyn Clock>,
}

/// `run_planning(task, previous, changed_devices, plan_ttl_seconds)`: plan a task.
///
/// # Errors
///
/// `ValueError` for an unknown device id, device ids whose results would overwrite each
/// other, an electrical plan that violates the allowed control values, an objective that
/// is not finite, or a control no operation mode carries; the errors of the parts.
pub fn run_planning<'a>(
    task: PlanningTask<'a>,
    run: PlanningRun<'_>,
) -> Result<PlanningOutcome<'a>> {
    check_output_names(&task)?;
    let affected = devices_of(&task, run.changed_devices)?;
    plan(
        task,
        run.previous,
        &affected,
        run.plan_ttl_seconds,
        run.clock,
    )
}

/// `_hold_valid_heat`: replaces the heat plan of every thermal device that violates the
/// allowed values. Returns the result and the number of violations of each replaced heat
/// source, by source id.
fn hold_valid_heat(
    task: &PlanningTask<'_>,
    objective: &Objective<'_>,
    search: &DeviceSearch<'_>,
    found: SearchResult,
    start: Option<&Plan>,
) -> Result<(SearchResult, Vec<(String, usize)>)> {
    let problem = &task.problem;
    let mut plan = found.plan.copy();
    let mut held = Vec::new();
    // `violations.setdefault(index, []).append(reason)`, then `sorted(violations.items())`.
    let mut violations: Vec<(i64, Vec<&str>)> = Vec::new();
    for violation in &found.violations {
        if violation.device == "thermal" {
            match violations
                .iter_mut()
                .find(|(index, _)| *index == violation.index)
            {
                Some(entry) => entry.1.push(&violation.reason),
                None => violations.push((violation.index, vec![&violation.reason])),
            }
        }
    }
    violations.sort_by_key(|(index, _)| *index);
    for (device, reasons) in &violations {
        let device = usize::try_from(*device).map_err(|_| Error::undefined("a negative device"))?;
        let unit = item(&problem.thermal, device)?;
        let mut candidates = Vec::new();
        if let Some(start) = start {
            candidates.push(row(&start.thermal_heat_w, device)?.to_vec());
        }
        candidates.push(clip_heat_plan(
            unit,
            row(&found.plan.thermal_heat_w, device)?,
        )?);
        candidates.push(vec![0.0; problem.slots()]);
        for heat in candidates {
            let cells = row_mut(&mut plan.thermal_heat_w, device)?;
            if cells.len() != heat.len() {
                return Err(Error::value(
                    "could not broadcast the heat plan into its row",
                ));
            }
            cells.copy_from_slice(&heat);
            let still = check_plan(
                problem,
                &plan,
                Some(search.space()),
                Some(search.settings()),
            )?
            .iter()
            .any(|v| v.device == "thermal" && v.index == device as i64);
            if !still {
                break;
            }
        }
        held.push((
            item(&task.thermal, device)?.source_id.clone(),
            reasons.len(),
        ));
        eos_log::warning!(
            MODULE,
            "The heat plan of {} violates the allowed values ({}); it is replaced by a valid \
             one.",
            unit.name(),
            reasons[0]
        );
    }
    let result = simulate(problem, &plan, 0, None, None, None)?;
    let objective_value = objective.evaluate(&plan, &result, None)?;
    let violations = check_plan(
        problem,
        &plan,
        Some(search.space()),
        Some(search.settings()),
    )?;
    Ok((
        SearchResult {
            plan,
            objective: objective_value,
            violations,
            ..found
        },
        held,
    ))
}

/// `_protection_warnings`: a warning for every zone whose planned room falls below its
/// protection minimum.
fn protection_warnings(
    task: &PlanningTask<'_>,
    result: &SimulationResult,
) -> Result<Vec<PlanningWarning>> {
    let mut warnings = Vec::new();
    let Some(thermal) = result.thermal.as_ref() else {
        return Ok(warnings);
    };
    let slots = task.problem.slots();
    for (device, info) in task.thermal.iter().enumerate() {
        let temperature = item(thermal.temperature_c(), device)?;
        let all = column(temperature, usize::MAX, 0)?;
        let rooms = all.get(1..).unwrap_or(&[]);
        let protection = info.params.protection_min_c();
        let mut limits = Vec::with_capacity(rooms.len());
        for position in 1..=rooms.len() {
            let band = position.min(slots.saturating_sub(1));
            limits.push(*item(protection, band)?);
        }
        let below: Vec<usize> = rooms
            .iter()
            .zip(&limits)
            .enumerate()
            .filter(|(_, (room, limit))| room < limit)
            .map(|(index, _)| index)
            .collect();
        if let Some(&first_below) = below.first() {
            let first = first_below + 1;
            let lowest = rooms.iter().copied().fold(f64::INFINITY, |a, b| {
                if a.is_nan() || b.is_nan() {
                    f64::NAN
                } else {
                    eos_numeric::py::min(a, b)
                }
            });
            warnings.push(PlanningWarning::new(
                THERMAL_PROTECTION_VIOLATED,
                format!(
                    "The room of zone {} falls below its protection minimum {} C from slot {first} \
                     ({}) on, lowest {} C; heating blocks stay in force.",
                    info.zone_id,
                    float_fixed(limits[first_below], 1),
                    task.grid.slot_start(first as i64)?.isoformat('T')?,
                    float_fixed(lowest, 1)
                ),
                vec![info.source_id.clone()],
            ));
        }
    }
    Ok(warnings)
}

/// `{kind: count}` of a tally.
fn counts(tally: &Tally<u64>) -> Value {
    crate::solutionmodel::dict(
        tally
            .entries
            .iter()
            .map(|(kind, count)| (kind.clone(), Value::from(*count as i64)))
            .collect(),
    )
}

/// `{kind: round(value, 6)}` of a tally.
fn rounded(tally: &Tally<f64>) -> Result<Value> {
    Ok(crate::solutionmodel::dict(
        tally
            .entries
            .iter()
            .map(|(kind, value)| {
                let value = eos_numeric::py::round_ndigits(*value, 6).map_err(|e| Error::of(&e))?;
                Ok((kind.clone(), Value::Float(value)))
            })
            .collect::<Result<Vec<_>>>()?,
    ))
}

/// The statistics dict of a search.
fn statistics_of(found: &SearchResult) -> Result<Statistics> {
    let stats = &found.stats;
    let int = |value: u64| Value::from(value as i64);
    let seconds = eos_numeric::py::round_ndigits(stats.seconds.get("total").unwrap_or(0.0), 3)
        .map_err(|e| Error::of(&e))?;
    Ok(vec![
        ("passes".into(), int(stats.passes)),
        ("starts".into(), int(stats.starts)),
        ("winner".into(), Value::from(stats.winner.as_str())),
        ("stop".into(), Value::from(stats.stop.as_str())),
        ("accepted".into(), counts(&stats.accepted)),
        ("rejected".into(), counts(&stats.rejected)),
        ("unchanged".into(), counts(&stats.unchanged)),
        ("pruned".into(), counts(&stats.pruned)),
        ("excess_eur".into(), rounded(&stats.excess_eur)?),
        ("excess_max_eur".into(), rounded(&stats.excess_max_eur)?),
        ("full_simulations".into(), int(stats.full_simulations)),
        ("partial_simulations".into(), int(stats.partial_simulations)),
        ("clipped_slots".into(), int(stats.clipped_slots)),
        ("seconds".into(), Value::Float(seconds)),
    ])
}

/// `_plan`: search one task and build its representations.
fn plan<'a>(
    mut task: PlanningTask<'a>,
    previous: Option<&WarmStart>,
    affected: &[DeviceRef],
    plan_ttl_seconds: i64,
    clock: Option<&mut dyn Clock>,
) -> Result<PlanningOutcome<'a>> {
    let start = shifted_start(&task, previous)?;
    let (found, result, terminal_value) = {
        let problem = &task.problem;
        let objective = Objective::new(problem, Some(task.objective.clone()))?;
        let search = DeviceSearch::new(problem, &objective, Some(&task.space), Some(&task.search))?;
        let mut found = match clock {
            Some(clock) => search.solve_with_clock(start.as_ref(), affected, clock)?,
            None => search.solve(start.as_ref(), affected)?,
        };
        let mut held = Vec::new();
        if found.violations.iter().any(|v| v.device == "thermal") {
            (found, held) = hold_valid_heat(&task, &objective, &search, found, start.as_ref())?;
        }
        if let Some(first) = found.violations.first() {
            return Err(Error::value(format!(
                "The plan violates the allowed values ({} times), first: {} {}, slot {}: {}.",
                found.violations.len(),
                first.device,
                first.index,
                first.slot,
                first.reason
            )));
        }
        if !found.objective.total_eur.is_finite() {
            return Err(Error::rejection(
                "The objective of the plan is not finite. Check for very large prices, penalties \
                 and values of vehicle energy (soc_value_steps).",
            ));
        }
        let result = simulate(problem, &found.plan, 0, None, None, None)?;
        let terminal_energy = objective.terminal_energy_wh(&result.final_soc_wh)?;
        let terminal_value = terminal_value_of(
            &task,
            &found.objective,
            terminal_energy,
            Some(objective.curve()),
        )?;
        (found, result, (terminal_value, held))
    };
    let (terminal_value, held) = terminal_value;
    let statistics = statistics_of(&found)?;
    let failed = found.stats.unchanged.get("thermal_failed").unwrap_or(0);
    let protection = protection_warnings(&task, &result)?;
    task.warnings.extend(protection);
    if !held.is_empty() {
        let parts: Vec<String> = held
            .iter()
            .map(|(source, count)| format!("{source}: {count} violations"))
            .collect();
        task.warnings.push(PlanningWarning::new(
            THERMAL_HEAT_PLAN_FAILED,
            format!(
                "The heat plan violated the allowed values and was replaced by the last valid \
                 heat plan (or no heat): {}.",
                parts.join(", ")
            ),
            held.iter().map(|(source, _)| source.clone()).collect(),
        ));
    }
    if failed > 0 {
        let devices = found
            .stats
            .failed_heat_sources
            .iter()
            .map(|&index| Ok(item(&task.thermal, index)?.source_id.clone()))
            .collect::<Result<Vec<_>>>()?;
        task.warnings.push(PlanningWarning::new(
            THERMAL_HEAT_PLAN_FAILED,
            format!(
                "The heat plan could not be computed {failed} times during the search (solver \
                 failure, see the log); the heat plan of the other results was kept."
            ),
            devices,
        ));
    }
    let parts = OutcomeParts {
        breakdown: found.objective,
        start_breakdown: found.start_objective,
        statistics,
        warm_started: start.is_some(),
        terminal_value,
        plan_ttl_seconds,
    };
    build_outcome(task, found.plan, result, parts)
}
