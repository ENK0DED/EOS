//! The solution of the device by device optimizer in the types EOS, endpoints and adapters
//! use: port of `optimization/solution.py`.
//!
//! From a [`PlanningTask`], the best [`Plan`] and its simulation this module builds the
//! `OptimizationSolution` (series per slot, here [`OptimizationSolution`] with plain
//! columns), the `EnergyManagementPlan` (instructions, the model of `eos-emplan`) and one
//! `ThermalPlan` per heat source (the model of `eos-thermal`). A plan can be read back
//! from the series and from the instructions ([`plan_from_frames`],
//! [`plan_from_instructions`]).
//!
//! The modes of a battery (`grid charge g, discharge ceiling d, PV charge p, export e`):
//! IDLE `g=0, d=0, p=0, e=0`; NON_EXPORT `p=1`; SELF_CONSUMPTION `d>0, p=1` (factor `d`);
//! FORCED_CHARGE `g>0, p=1` (factor `g`); GRID_SUPPORT_EXPORT `d=1, p=0, e>0` (factor
//! `e`). Every other combination is refused with the slot.

use std::sync::Arc;

use eos_appliance::appliancescheduling::START_GRACE_SECONDS;
use eos_coremodel::pydantic::{DumpArgs, model_dump};
use eos_emplan::emplan::{ddbc, frbc, plan as emplan};
use eos_kernel::simulate::{SimulationResult, simulate};
use eos_kernel::{Plan, PlanningProblem};
use eos_numeric::pyfmt::{float_fixed, float_repr};
use eos_numeric::{NdArray, np};
use eos_objective::objective::ObjectiveBreakdown;
use eos_objective::reserve::reserve_import_threshold_w;
use eos_objective::tailvalue::{tail_diagnostics, tail_plan};
use eos_objective::terminalvalue::ValueCurve;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::Value;
use eos_pydantic_time::objects::from_datetime;
use eos_search::actions::slot_scale;
use eos_thermal::thermalmodels::{temperature_interval, thermal_plan};
use eos_time::datetime::{DateTime, DtClass};
use eos_time::datetimeutil::{Formatted, Input, to_datetime};
use eos_time::tz::{self, TzArg};

use crate::devicesabc::{ApplianceOperationMode, BatteryOperationMode};
use crate::error::{Error, Result};
use crate::grid::add_seconds;
use crate::pyops::format_g;
use crate::solutionmodel::{
    dict, floats, instantiate, ohmrakel42_solution, storage_control_limits, strings,
    tail_diagnostics_value, tail_plan_slot_value, terminal_value_curve_report,
    terminal_value_report, warning_value,
};
use crate::task::{PlanningTask, PlanningWarning};

/// `LEVEL_TOLERANCE`.
pub const LEVEL_TOLERANCE: f64 = 1e-9;
/// `VEHICLE_TARGET_UNREACHABLE`: code of the warning for a vehicle whose charge target the
/// plan does not reach.
pub const VEHICLE_TARGET_UNREACHABLE: &str = "vehicle_target_unreachable";
/// `VEHICLE_TARGET_TOLERANCE_PCT` \[percentage points\].
pub const VEHICLE_TARGET_TOLERANCE_PCT: f64 = 0.1;
/// `PLAN_SOURCE`.
pub const PLAN_SOURCE: &str = "EOS OHMRAKEL42 optimizer";
/// `PLAN_MARGIN_K`: margin below the planned room temperature of a slot from which an
/// executor heats \[K\].
pub const PLAN_MARGIN_K: f64 = 0.2;

/// An operation mode and its factor; the mode is the value of its enum member.
pub type Mode = (&'static str, f64);

// ---------------------------------------------------------------- array helpers

/// `array[index]` of an array of two dimensions.
pub(crate) fn row<T>(array: &NdArray<T>, index: usize) -> Result<&[T]> {
    let [rows, columns] = *array.shape() else {
        return Err(Error::undefined("expected an array of two dimensions"));
    };
    if index >= rows {
        return Err(Error::new(
            "IndexError",
            format!("index {index} is out of bounds for axis 0 with size {rows}"),
        ));
    }
    array
        .as_slice()
        .get(index * columns..(index + 1) * columns)
        .ok_or_else(|| Error::undefined("an array shorter than its shape"))
}

/// `array[index]` of an array of two dimensions, to change.
pub(crate) fn row_mut<T>(array: &mut NdArray<T>, index: usize) -> Result<&mut [T]> {
    let [rows, columns] = *array.shape() else {
        return Err(Error::undefined("expected an array of two dimensions"));
    };
    if index >= rows {
        return Err(Error::new(
            "IndexError",
            format!("index {index} is out of bounds for axis 0 with size {rows}"),
        ));
    }
    array
        .as_mut_slice()
        .get_mut(index * columns..(index + 1) * columns)
        .ok_or_else(|| Error::undefined("an array shorter than its shape"))
}

/// `array[:rows, column]` of an array of two dimensions.
pub(crate) fn column(array: &NdArray<f64>, rows: usize, column: usize) -> Result<Vec<f64>> {
    let [count, columns] = *array.shape() else {
        return Err(Error::undefined("expected an array of two dimensions"));
    };
    if column >= columns {
        return Err(Error::new(
            "IndexError",
            format!("index {column} is out of bounds for axis 1 with size {columns}"),
        ));
    }
    let data = array.as_slice();
    Ok((0..rows.min(count))
        .filter_map(|r| data.get(r * columns + column).copied())
        .collect())
}

/// `values[index]` of a sequence, the `IndexError` of a tuple outside it.
pub(crate) fn item<T>(values: &[T], index: usize) -> Result<&T> {
    values
        .get(index)
        .ok_or_else(|| Error::new("IndexError", "tuple index out of range"))
}

// ---------------------------------------------------------------- modes

/// `battery_operation(grid_charge, discharge_limit, pv_charge, export,
/// carries_pv_limit=...)`: the operation mode and factor of the controls of one battery and
/// slot. With `carries_pv_limit` the instructions of the battery carry the PV charge
/// ceiling as a power.
///
/// # Errors
///
/// `ValueError` for a combination the operation modes cannot carry.
pub fn battery_operation(
    g: f64,
    d: f64,
    p: f64,
    e: f64,
    carries_pv_limit: bool,
) -> Result<(BatteryOperationMode, f64)> {
    let pv_on = p > LEVEL_TOLERANCE;
    let pv_full = p > 1.0 - LEVEL_TOLERANCE;
    let (g_r, d_r, p_r, e_r) = (float_repr(g), float_repr(d), float_repr(p), float_repr(e));
    if g > 0.0 {
        if d > 0.0 || e > 0.0 || !pv_full {
            return Err(Error::value(format!(
                "Grid charging together with discharging, export or limited PV charging is \
                 illegal (g={g_r}, d={d_r}, p={p_r}, e={e_r})."
            )));
        }
        return Ok((BatteryOperationMode::ForcedCharge, g));
    }
    if e > 0.0 {
        if pv_on || (d - 1.0).abs() > LEVEL_TOLERANCE {
            return Err(Error::value(format!(
                "No operation mode carries export with PV charging on or with a discharge \
                 ceiling below 1 (d={d_r}, p={p_r}, e={e_r})."
            )));
        }
        return Ok((BatteryOperationMode::GridSupportExport, e));
    }
    if pv_on && !pv_full && !carries_pv_limit {
        return Err(Error::value(format!(
            "No operation mode carries a PV charge limit (p={p_r}); set \
             adapter_supports_pv_charge_limit of the battery."
        )));
    }
    if d > 0.0 {
        if !pv_on && !carries_pv_limit {
            return Err(Error::value(format!(
                "No operation mode carries discharging with PV charging switched off (d={d_r}); \
                 disable pv_charge_switchable of the battery."
            )));
        }
        return Ok((BatteryOperationMode::SelfConsumption, d));
    }
    if pv_on {
        return Ok((BatteryOperationMode::NonExport, 1.0));
    }
    Ok((BatteryOperationMode::Idle, 1.0))
}

/// `repr()` of a Python str.
fn str_repr(text: &str) -> String {
    Value::from(text).repr()
}

/// `battery_controls(mode, factor)`: `(grid charge, discharge ceiling, PV charge,
/// export)`, the inverse of [`battery_operation`].
///
/// # Errors
///
/// `ValueError` for a mode the optimizer does not use.
pub fn battery_controls(mode: &str, factor: f64) -> Result<(f64, f64, f64, f64)> {
    match BatteryOperationMode::from_value(mode) {
        Some(BatteryOperationMode::Idle) => Ok((0.0, 0.0, 0.0, 0.0)),
        Some(BatteryOperationMode::NonExport) => Ok((0.0, 0.0, 1.0, 0.0)),
        Some(BatteryOperationMode::SelfConsumption) => Ok((0.0, factor, 1.0, 0.0)),
        Some(BatteryOperationMode::ForcedCharge) => Ok((factor, 0.0, 1.0, 0.0)),
        Some(BatteryOperationMode::GridSupportExport) => Ok((0.0, 1.0, 0.0, factor)),
        _ => Err(Error::value(format!(
            "The operation mode {} is not used for batteries of this optimizer.",
            str_repr(mode)
        ))),
    }
}

/// `vehicle_operation(level)`.
#[must_use]
pub fn vehicle_operation(level: f64) -> (BatteryOperationMode, f64) {
    if level > 0.0 {
        (BatteryOperationMode::GridSupportImport, level)
    } else {
        (BatteryOperationMode::Idle, 1.0)
    }
}

/// `vehicle_level(mode, factor)`: the inverse of [`vehicle_operation`].
///
/// # Errors
///
/// `ValueError` for a mode the optimizer does not use for vehicles.
pub fn vehicle_level(mode: &str, factor: f64) -> Result<f64> {
    match BatteryOperationMode::from_value(mode) {
        Some(BatteryOperationMode::GridSupportImport) => Ok(factor),
        Some(BatteryOperationMode::Idle) => Ok(0.0),
        _ => Err(Error::value(format!(
            "The operation mode {} is not used for vehicles of this optimizer.",
            str_repr(mode)
        ))),
    }
}

/// `len(task.problem.appliances[index].run_energy_wh)`.
fn run_length(problem: &PlanningProblem, index: usize) -> Result<usize> {
    Ok(item(&problem.appliances, index)?.run_energy_wh.len())
}

/// `running[start:end] = True` with Python's slice bounds.
fn set_slice(mask: &mut [bool], start: i64, end: i64) {
    let len = mask.len() as i64;
    let clip = |i: i64| -> usize {
        let i = if i < 0 { (i + len).max(0) } else { i.min(len) };
        i as usize
    };
    let (start, end) = (clip(start), clip(end));
    if start < end {
        mask[start..end].iter_mut().for_each(|m| *m = true);
    }
}

/// `appliance_running(task, plan, index)`: per slot whether an appliance runs.
///
/// # Errors
///
/// `IndexError` for an appliance the task does not have.
pub fn appliance_running(task: &PlanningTask<'_>, plan: &Plan, index: usize) -> Result<Vec<bool>> {
    let slots = task.problem.slots();
    let length = run_length(&task.problem, index)? as i64;
    let mut running = vec![false; slots];
    set_slice(
        &mut running,
        0,
        *item(&task.appliance_pinned_end_slots, index)?,
    );
    for &start in row(&plan.appliance_starts, index)? {
        if start >= 0 {
            set_slice(&mut running, start, start.saturating_add(length));
        }
    }
    Ok(running)
}

/// `_period_in_progress(task, index)`: the rest of the run in progress of an appliance,
/// from the start of slot 0 on. It lasts to its expected end; past it, through slot 0, as
/// the device still reports it.
fn period_in_progress(
    task: &PlanningTask<'_>,
    index: usize,
) -> Result<Option<(DateTime, DateTime)>> {
    let model = &item(&task.appliance_inputs, index)?.model;
    let Some(end) = &model.pinned_end_datetime else {
        return Ok(None);
    };
    let mut end = end.clone();
    if end.timestamp()? <= task.grid.observation.timestamp()? {
        end = task
            .grid
            .slot_start(*item(&task.appliance_pinned_end_slots, index)?)?;
    }
    Ok(Some((task.grid.start.clone(), end)))
}

/// `appliance_periods(task, plan, index)`: the actual start and end of the times an
/// appliance runs, in order.
///
/// A cycle in slot 0 starts at the time of the planning and not with the slot, so its end
/// lies within a slot. Cycles that touch or overlap are one period.
///
/// # Errors
///
/// `IndexError` for an appliance the task does not have, the errors of the date-times.
pub fn appliance_periods(
    task: &PlanningTask<'_>,
    plan: &Plan,
    index: usize,
) -> Result<Vec<(DateTime, DateTime)>> {
    let mut runs: Vec<(DateTime, DateTime)> =
        period_in_progress(task, index)?.into_iter().collect();
    for &slot in row(&plan.appliance_starts, index)? {
        if slot < 0 {
            continue;
        }
        let now = slot == 0 && task.grid.first_slot_fraction()? < 1.0;
        let begin = if now {
            task.grid.observation.clone()
        } else {
            task.grid.slot_start(slot)?
        };
        let end = item(&task.appliance_inputs, index)?
            .model
            .run_end_datetime(slot, &task.grid.start)?;
        runs.push((begin, end));
    }
    let mut periods: Vec<(DateTime, DateTime)> = Vec::new();
    for (begin, end) in runs {
        match periods.last_mut() {
            Some(last) if begin.timestamp()? <= last.1.timestamp()? => {
                if end.timestamp()? > last.1.timestamp()? {
                    last.1 = end;
                }
            }
            _ => periods.push((begin, end)),
        }
    }
    Ok(periods)
}

/// `appliance_starts_from_periods(task, index, periods)`: the cycle starts that give
/// periods (the inverse of [`appliance_periods`]). `periods` holds the time stamps of the
/// start and end of each period.
///
/// # Errors
///
/// `ValueError` if a period is no whole number of runs. At the end of the horizon, a run
/// may be cut by the grace for a start shortly after the start of slot 0.
pub fn appliance_starts_from_periods(
    task: &PlanningTask<'_>,
    index: usize,
    periods: &[(f64, f64)],
) -> Result<Vec<i64>> {
    let grid = &task.grid;
    let zone = grid
        .start
        .timezone_name()
        .filter(|name| !name.is_empty())
        .unwrap_or_else(|| "UTC".to_owned());
    let horizon_end = grid.slot_start(task.problem.slots() as i64)?.timestamp()?;
    let model = &item(&task.appliance_inputs, index)?.model;
    let in_progress = period_in_progress(task, index)?;
    let origin = grid.start.timestamp()?;
    let mut starts = Vec::new();
    for &(begin, end) in periods {
        let mut moment = begin;
        if let Some((_, rest_end)) = &in_progress
            && begin <= origin
        {
            // Cycles of the plan may follow without a break.
            moment = rest_end.timestamp()?;
        }
        while moment < end - 1e-3 {
            let slot =
                eos_numeric::py::floor_div(moment - origin + 1e-3, grid.interval_seconds as f64)
                    .map_err(|_| Error::new("ZeroDivisionError", "float floor division by zero"))?;
            if !slot.is_finite() || slot.abs() >= 9.0e18 {
                return Err(Error::undefined("a slot beyond 64 bits"));
            }
            let slot = slot as i64;
            starts.push(slot);
            let run_end = model.run_end_datetime(slot, &grid.start)?.timestamp()?;
            // A start in slot 0 within the grace counts as one at the start of the slot.
            let nominal_end = origin + model.run_duration_seconds;
            let cut_by_horizon = slot == 0
                && nominal_end <= horizon_end + 1e-3
                && horizon_end + 1e-3 <= end + 2e-3
                && run_end - nominal_end <= START_GRACE_SECONDS;
            // A run shorter than a slot cannot be followed by another one in the same slot.
            if run_end <= moment + 1e-3 || (run_end > end + 1.0 && !cut_by_horizon) {
                let text = |stamp: f64| -> Result<String> {
                    match to_datetime(
                        &Input::Float(stamp),
                        &Input::None,
                        &Input::Str(zone.clone()),
                        false,
                        false,
                    )? {
                        Formatted::Value(moment) => Ok(moment.isoformat(' ')?),
                        Formatted::Text(text) => Ok(text),
                    }
                };
                return Err(Error::value(format!(
                    "The time {} to {} of appliance {} is no whole number of runs of {} s.",
                    text(begin)?,
                    text(end)?,
                    item(&task.appliance_ids, index)?,
                    format_g(model.run_duration_seconds)
                )));
            }
            moment = run_end;
        }
    }
    Ok(starts)
}

/// `appliance_starts_from_running(task, index, running)`: the cycle starts that give a
/// running mask.
///
/// # Errors
///
/// `ValueError` if a stretch is no whole number of runs.
pub fn appliance_starts_from_running(
    task: &PlanningTask<'_>,
    index: usize,
    running: &[bool],
) -> Result<Vec<i64>> {
    let length = run_length(&task.problem, index)?;
    let mut mask = running.to_vec();
    let pinned = *item(&task.appliance_pinned_end_slots, index)?;
    let mut cleared = vec![false; mask.len()];
    set_slice(&mut cleared, 0, pinned);
    for (m, c) in mask.iter_mut().zip(&cleared) {
        if *c {
            *m = false;
        }
    }
    let mut starts = Vec::new();
    let mut slot = 0;
    while slot < mask.len() {
        if !mask[slot] {
            slot += 1;
            continue;
        }
        let mut end = slot;
        while end < mask.len() && mask[end] {
            end += 1;
        }
        if length == 0 {
            return Err(Error::new(
                "ZeroDivisionError",
                "integer division or modulo by zero",
            ));
        }
        let (count, rest) = ((end - slot) / length, (end - slot) % length);
        if rest != 0 {
            return Err(Error::value(format!(
                "The running slots {slot}..{} of appliance {} are no whole number of runs of \
                 {length} slots.",
                end - 1,
                item(&task.appliance_ids, index)?
            )));
        }
        starts.extend((0..count).map(|k| (slot + length * k) as i64));
        slot = end;
    }
    Ok(starts)
}

/// `controls_of(task, plan)`: the plan as the table of `Ohmrakel42Solution.controls`.
///
/// # Errors
///
/// `IndexError` for a plan with fewer devices than the task.
pub fn controls_of(task: &PlanningTask<'_>, plan: &Plan) -> Result<Vec<(String, Vec<f64>)>> {
    let mut controls: Vec<(String, Vec<f64>)> = Vec::new();
    for (index, device) in task.battery_ids.iter().enumerate() {
        insert(
            &mut controls,
            format!("{device}_grid_charge"),
            row(&plan.battery_grid_charge, index)?.to_vec(),
        );
        insert(
            &mut controls,
            format!("{device}_discharge_limit"),
            row(&plan.battery_discharge_limit, index)?.to_vec(),
        );
        insert(
            &mut controls,
            format!("{device}_pv_charge"),
            row(&plan.battery_pv_charge, index)?.to_vec(),
        );
        insert(
            &mut controls,
            format!("{device}_export"),
            row(&plan.battery_export, index)?.to_vec(),
        );
    }
    for (index, device) in task.vehicle_ids.iter().enumerate() {
        insert(
            &mut controls,
            format!("{device}_charge"),
            row(&plan.vehicle_charge, index)?.to_vec(),
        );
    }
    for (index, device) in task.appliance_ids.iter().enumerate() {
        let starts = row(&plan.appliance_starts, index)?
            .iter()
            .map(|&s| s as f64)
            .collect();
        insert(&mut controls, format!("{device}_starts"), starts);
    }
    for (index, info) in task.thermal.iter().enumerate() {
        insert(
            &mut controls,
            format!("{}_heat_w", info.source_id),
            row(&plan.thermal_heat_w, index)?.to_vec(),
        );
    }
    Ok(controls)
}

/// `HOUSE_COLUMNS`: columns of the solution frame that belong to no device.
pub const HOUSE_COLUMNS: [&str; 11] = [
    "load_energy_wh",
    "grid_feedin_energy_wh",
    "grid_consumption_energy_wh",
    "costs_amt",
    "revenue_amt",
    "losses_energy_wh",
    "genetic_ac_charge_factor",
    "genetic_dc_charge_factor",
    "genetic_discharge_allowed_factor",
    "genetic_battery_grid_export_allowed_factor",
    "genetic_ev_charge_factor",
];
/// `FORECAST_COLUMNS`: columns of the prediction frame that belong to no device.
pub const FORECAST_COLUMNS: [&str; 5] = [
    "pvforecast_ac_energy_wh",
    "loadforecast_energy_wh",
    "elec_price_amt_kwh",
    "feed_in_tariff_amt_kwh",
    "weather_air_temp_celcius",
];
/// `HEAT_SOURCE_COLUMNS`: columns of the prediction frame per heat source.
pub const HEAT_SOURCE_COLUMNS: [&str; 5] = [
    "planned_heat_w",
    "presence_probability",
    "presence_comfort_weight",
    "planned_electric_w",
    "room_temperature_c",
];

/// The names of one table of [`output_names`]: `(device id, name)`.
pub type OutputNames = Vec<(String, String)>;

/// `output_names(task)`: the names the results are published under, each with the device
/// it belongs to. Per table (`controls`, `solution`, `prediction`) the pairs `(device id,
/// name)`, with an empty id for the figures of the house.
#[must_use]
pub fn output_names(task: &PlanningTask<'_>) -> [(&'static str, OutputNames); 3] {
    fn modes(names: &mut OutputNames, device: &str, all: &[&'static str]) {
        for mode in all {
            for part in ["op_mode", "op_factor"] {
                names.push((
                    device.to_owned(),
                    format!("{device}_{}_{part}", mode.to_lowercase()),
                ));
            }
        }
    }
    let house = |names: &[&str]| -> OutputNames {
        std::iter::once("date_time")
            .chain(names.iter().copied())
            .map(|name| (String::new(), name.to_owned()))
            .collect()
    };
    let battery_names = battery_mode_names();
    let appliance_names: Vec<&'static str> = ApplianceOperationMode::ALL
        .iter()
        .map(|mode| mode.as_str())
        .collect();
    let mut controls = OutputNames::new();
    let mut solution = house(&HOUSE_COLUMNS);
    let mut prediction = house(&FORECAST_COLUMNS);
    for device in &task.battery_ids {
        for part in ["grid_charge", "discharge_limit", "pv_charge", "export"] {
            controls.push((device.clone(), format!("{device}_{part}")));
        }
        solution.push((device.clone(), format!("{device}_soc_factor")));
        modes(&mut solution, device, &battery_names);
    }
    for device in &task.vehicle_ids {
        controls.push((device.clone(), format!("{device}_charge")));
        for part in ["soc_factor", "energy_wh"] {
            solution.push((device.clone(), format!("{device}_{part}")));
        }
        modes(&mut solution, device, &battery_names);
    }
    for device in &task.appliance_ids {
        controls.push((device.clone(), format!("{device}_starts")));
        solution.push((device.clone(), format!("{device}_energy_wh")));
        modes(&mut solution, device, &appliance_names);
    }
    for info in &task.thermal {
        let device = &info.source_id;
        controls.push((device.clone(), format!("{device}_heat_w")));
        for part in HEAT_SOURCE_COLUMNS {
            prediction.push((device.clone(), format!("{device}_{part}")));
        }
    }
    [
        ("controls", controls),
        ("solution", solution),
        ("prediction", prediction),
    ]
}

/// `check_output_names(task)`: no device overwrites the results of another one or of the
/// house.
///
/// # Errors
///
/// `PlanningRejection` if two names are equal, e.g. the grid charging of battery `bat` and
/// the charging of vehicle `bat_grid`.
pub fn check_output_names(task: &PlanningTask<'_>) -> Result<()> {
    for (_, names) in output_names(task) {
        let mut owners: Vec<(&str, &str)> = Vec::new();
        for (device, name) in &names {
            if let Some((_, owner)) = owners.iter().find(|(known, _)| *known == name) {
                let ids = [*owner, device.as_str()]
                    .iter()
                    .filter(|id| !id.is_empty())
                    .map(|id| str_repr(id))
                    .collect::<Vec<_>>()
                    .join(" and ");
                return Err(Error::rejection(format!(
                    "The results of the device {ids} would overwrite others: the name {} is \
                     not unique. Change a device id.",
                    str_repr(name)
                )));
            }
            owners.push((name, device));
        }
    }
    Ok(())
}

/// `dict[key] = value`: a key that is there keeps its place.
fn insert<T>(entries: &mut Vec<(String, T)>, key: String, value: T) {
    match entries.iter_mut().find(|(k, _)| *k == key) {
        Some(entry) => entry.1 = value,
        None => entries.push((key, value)),
    }
}

// ---------------------------------------------------------------- series per slot

/// A column of a frame: floats, or the objects of a series with missing values.
#[derive(Debug, Clone, PartialEq)]
pub enum Column {
    /// A float column.
    Floats(Vec<f64>),
    /// An object column of floats and `None`.
    Optional(Vec<Option<f64>>),
}

impl Column {
    fn len(&self) -> usize {
        match self {
            Self::Floats(values) => values.len(),
            Self::Optional(values) => values.len(),
        }
    }
}

/// A frame of one row per slot: the index (the slot starts, also the column `date_time`
/// that comes first) and the other columns in their order.
#[derive(Debug, Clone)]
pub struct Frame {
    /// The slot starts.
    pub index: Vec<DateTime>,
    /// The columns after `date_time`.
    pub columns: Vec<(String, Column)>,
}

impl Frame {
    /// Returns a column by name.
    #[must_use]
    pub fn column(&self, name: &str) -> Option<&Column> {
        self.columns
            .iter()
            .find(|(key, _)| key == name)
            .map(|(_, c)| c)
    }

    /// The floats of a column, the `KeyError` of a missing one.
    fn floats(&self, name: &str) -> Result<Vec<f64>> {
        match self.column(name) {
            Some(Column::Floats(values)) => Ok(values.clone()),
            Some(Column::Optional(values)) => {
                Ok(values.iter().map(|v| v.unwrap_or(f64::NAN)).collect())
            }
            None => Err(Error::key(name)),
        }
    }
}

/// `pd.DataFrame(columns, index=index)`: every column of the length of the index.
fn frame(index: &[DateTime], columns: Vec<(String, Column)>) -> Result<Frame> {
    for (_, values) in &columns {
        if values.len() != index.len() {
            return Err(Error::value(format!(
                "Length of values ({}) does not match length of index ({})",
                values.len(),
                index.len()
            )));
        }
    }
    Ok(Frame {
        index: index.to_vec(),
        columns,
    })
}

/// `_mode_columns`: the `<device>_<mode>_op_mode` and `_op_factor` columns of every mode.
fn mode_columns(
    frame: &mut Vec<(String, Column)>,
    device: &str,
    modes: &[Mode],
    all: &[&'static str],
) {
    for mode in all {
        let lower = mode.to_lowercase();
        insert(
            frame,
            format!("{device}_{lower}_op_mode"),
            Column::Floats(
                modes
                    .iter()
                    .map(|(m, _)| if m == mode { 1.0 } else { 0.0 })
                    .collect(),
            ),
        );
        insert(
            frame,
            format!("{device}_{lower}_op_factor"),
            Column::Floats(
                modes
                    .iter()
                    .map(|(m, f)| if m == mode { *f } else { 0.0 })
                    .collect(),
            ),
        );
    }
}

fn battery_mode_names() -> Vec<&'static str> {
    BatteryOperationMode::ALL
        .iter()
        .map(|m| m.as_str())
        .collect()
}

/// `battery_modes(task, plan, index)`: the operation mode and factor per slot.
///
/// # Errors
///
/// The `ValueError` of [`battery_operation`] with the battery and slot.
pub fn battery_modes(task: &PlanningTask<'_>, plan: &Plan, index: usize) -> Result<Vec<Mode>> {
    let carries_pv_limit = task.search.pv_limitable_of(index);
    let grid = row(&plan.battery_grid_charge, index)?;
    let discharge = row(&plan.battery_discharge_limit, index)?;
    let pv = row(&plan.battery_pv_charge, index)?;
    let export = row(&plan.battery_export, index)?;
    (0..task.problem.slots())
        .map(|slot| {
            let at = |values: &[f64]| item(values, slot).copied();
            match battery_operation(
                at(grid)?,
                at(discharge)?,
                at(pv)?,
                at(export)?,
                carries_pv_limit,
            ) {
                Ok((mode, factor)) => Ok((mode.as_str(), factor)),
                Err(error) => Err(Error::value(format!(
                    "Battery {}, slot {slot}: {}",
                    item(&task.battery_ids, index)?,
                    error.message
                ))),
            }
        })
        .collect()
}

/// `pv_charge_limits_w(task, plan, index)`: the PV charge limit of a battery per slot
/// \[W\], `None` if its adapter applies none. The rated charge power stands for "no limit",
/// so every slot has a power to apply.
///
/// # Errors
///
/// `IndexError` for a battery the plan or the problem does not have.
pub fn pv_charge_limits_w(
    task: &PlanningTask<'_>,
    plan: &Plan,
    index: usize,
) -> Result<Option<Vec<f64>>> {
    if !task.search.pv_limitable_of(index) {
        return Ok(None);
    }
    let ceilings = row(&plan.battery_pv_charge, index)?;
    let rated_w = item(&task.problem.batteries, index)?.max_charge_power_w;
    Ok(Some(
        ceilings.iter().map(|ceiling| ceiling * rated_w).collect(),
    ))
}

/// `vehicle_modes(plan, index)`.
///
/// # Errors
///
/// `IndexError` for a vehicle the plan does not have.
pub fn vehicle_modes(plan: &Plan, index: usize) -> Result<Vec<Mode>> {
    Ok(row(&plan.vehicle_charge, index)?
        .iter()
        .map(|&level| {
            let (mode, factor) = vehicle_operation(level);
            (mode.as_str(), factor)
        })
        .collect())
}

/// `appliance_energy(task, plan, index)`: the energy of one appliance per slot \[Wh\].
///
/// # Errors
///
/// `IndexError` for an appliance the task does not have.
pub fn appliance_energy(task: &PlanningTask<'_>, plan: &Plan, index: usize) -> Result<Vec<f64>> {
    let params = item(&task.problem.appliances, index)?;
    let slots = task.problem.slots();
    let mut energy = vec![0.0; slots];
    if let Some(pinned) = &params.pinned_load_wh {
        for (e, p) in energy.iter_mut().zip(pinned) {
            *e += *p;
        }
    }
    let profile = &params.run_energy_wh;
    for &start in row(&plan.appliance_starts, index)? {
        if start >= 0 {
            let start = start as usize;
            let end = (start.saturating_add(profile.len())).min(slots);
            for slot in start..end {
                energy[slot] += profile[slot - start];
            }
        }
    }
    Ok(energy)
}

fn appliance_modes(running: &[bool]) -> Vec<Mode> {
    running
        .iter()
        .map(|&run| {
            let mode = if run {
                ApplianceOperationMode::Run
            } else {
                ApplianceOperationMode::Off
            };
            (mode.as_str(), 1.0)
        })
        .collect()
}

/// The slot starts of the task: `pd.date_range(start, periods=slots, freq=interval)`.
fn slot_index(task: &PlanningTask<'_>) -> Result<Vec<DateTime>> {
    (0..task.problem.slots())
        .map(|slot| add_seconds(&task.grid.start, slot as i64 * task.grid.interval_seconds))
        .collect()
}

/// `solution_frames(task, plan, result)`: the solution frame and the prediction frame.
///
/// # Errors
///
/// The `ValueError` of a control no mode carries, `IndexError` for missing devices.
pub fn solution_frames(
    task: &PlanningTask<'_>,
    plan: &Plan,
    result: &SimulationResult,
) -> Result<(Frame, Frame)> {
    let slots = task.problem.slots();
    let index = slot_index(task)?;
    let mut columns: Vec<(String, Column)> = vec![
        (
            "load_energy_wh".into(),
            Column::Floats(result.load_wh.clone()),
        ),
        (
            "grid_feedin_energy_wh".into(),
            Column::Floats(result.grid_export_wh.clone()),
        ),
        (
            "grid_consumption_energy_wh".into(),
            Column::Floats(result.grid_import_wh.clone()),
        ),
        ("costs_amt".into(), Column::Floats(result.cost_eur.clone())),
        (
            "revenue_amt".into(),
            Column::Floats(result.revenue_eur.clone()),
        ),
        (
            "losses_energy_wh".into(),
            Column::Floats(result.losses_wh.clone()),
        ),
    ];
    let battery_names = battery_mode_names();
    for (number, device) in task.battery_ids.iter().enumerate() {
        let soc = row(&result.soc_pct, number)?
            .iter()
            .map(|s| s / 100.0)
            .collect();
        insert(
            &mut columns,
            format!("{device}_soc_factor"),
            Column::Floats(soc),
        );
        mode_columns(
            &mut columns,
            device,
            &battery_modes(task, plan, number)?,
            &battery_names,
        );
        if let Some(limits) = pv_charge_limits_w(task, plan, number)? {
            insert(
                &mut columns,
                format!("{device}_pv_charge_limit_w"),
                Column::Floats(limits),
            );
        }
    }
    for (number, device) in task.vehicle_ids.iter().enumerate() {
        let soc = row(&result.vehicle_soc_pct, number)?
            .iter()
            .map(|s| s / 100.0)
            .collect();
        insert(
            &mut columns,
            format!("{device}_soc_factor"),
            Column::Floats(soc),
        );
        let energy = row(&result.charge_raw_wh, task.battery_ids.len() + number)?.to_vec();
        insert(
            &mut columns,
            format!("{device}_energy_wh"),
            Column::Floats(energy),
        );
        mode_columns(
            &mut columns,
            device,
            &vehicle_modes(plan, number)?,
            &battery_names,
        );
    }
    for (number, device) in task.appliance_ids.iter().enumerate() {
        insert(
            &mut columns,
            format!("{device}_energy_wh"),
            Column::Floats(appliance_energy(task, plan, number)?),
        );
        let modes = appliance_modes(&appliance_running(task, plan, number)?);
        for mode in [ApplianceOperationMode::Run, ApplianceOperationMode::Off] {
            let name = mode.as_str();
            let lower = name.to_lowercase();
            let flags: Vec<f64> = modes
                .iter()
                .map(|(m, _)| if *m == name { 1.0 } else { 0.0 })
                .collect();
            insert(
                &mut columns,
                format!("{device}_{lower}_op_mode"),
                Column::Floats(flags.clone()),
            );
            insert(
                &mut columns,
                format!("{device}_{lower}_op_factor"),
                Column::Floats(flags),
            );
        }
    }
    if task.battery_ids.len() <= 1 {
        let battery_column = |values: &NdArray<f64>, f: fn(f64) -> f64| -> Result<Column> {
            Ok(Column::Floats(if task.battery_ids.is_empty() {
                vec![0.0; slots]
            } else {
                row(values, 0)?.iter().map(|&v| f(v)).collect()
            }))
        };
        let same = |v: f64| v;
        insert(
            &mut columns,
            "genetic_ac_charge_factor".into(),
            battery_column(&plan.battery_grid_charge, same)?,
        );
        insert(
            &mut columns,
            "genetic_dc_charge_factor".into(),
            battery_column(&plan.battery_pv_charge, same)?,
        );
        insert(
            &mut columns,
            "genetic_discharge_allowed_factor".into(),
            battery_column(&plan.battery_discharge_limit, |v| {
                if v > 0.0 { 1.0 } else { 0.0 }
            })?,
        );
        insert(
            &mut columns,
            "genetic_battery_grid_export_allowed_factor".into(),
            battery_column(&plan.battery_export, same)?,
        );
    }
    if task.vehicle_ids.len() <= 1 {
        let values = if task.vehicle_ids.is_empty() {
            vec![0.0; slots]
        } else {
            row(&plan.vehicle_charge, 0)?.to_vec()
        };
        insert(
            &mut columns,
            "genetic_ev_charge_factor".into(),
            Column::Floats(values),
        );
    }
    let solution = frame(&index, columns)?;

    let forecasts = &task.forecasts;
    let control = forecasts.control_slots;
    let head = |values: &[f64]| values.iter().take(control).copied().collect::<Vec<_>>();
    let mut prediction: Vec<(String, Column)> = vec![
        (
            "pvforecast_ac_energy_wh".into(),
            Column::Floats(head(&forecasts.pv_wh)),
        ),
        (
            "loadforecast_energy_wh".into(),
            Column::Floats(head(&forecasts.load_wh)),
        ),
        (
            "elec_price_amt_kwh".into(),
            Column::Floats(
                head(&forecasts.price_per_wh)
                    .iter()
                    .map(|p| p * 1000.0)
                    .collect(),
            ),
        ),
        (
            "feed_in_tariff_amt_kwh".into(),
            Column::Floats(
                head(&forecasts.tariff_per_wh)
                    .iter()
                    .map(|p| p * 1000.0)
                    .collect(),
            ),
        ),
    ];
    if let Some(first) = task.thermal.first() {
        insert(
            &mut prediction,
            "weather_air_temp_celcius".into(),
            Column::Floats(first.params.outdoor_c().to_vec()),
        );
    }
    let thermal = result.thermal.as_ref();
    for (number, info) in task.thermal.iter().enumerate() {
        let hours = info.params.slot_hours();
        let id = &info.source_id;
        insert(
            &mut prediction,
            format!("{id}_planned_heat_w"),
            Column::Floats(row(&plan.thermal_heat_w, number)?.to_vec()),
        );
        if let Some(probability) = &info.presence_probability {
            if probability.len() != slots {
                return Err(Error::value(format!(
                    "Length of values ({}) does not match length of index ({slots})",
                    probability.len()
                )));
            }
            insert(
                &mut prediction,
                format!("{id}_presence_probability"),
                Column::Optional(probability.clone()),
            );
        }
        if let Some(weight) = &info.presence_comfort_weight {
            insert(
                &mut prediction,
                format!("{id}_presence_comfort_weight"),
                Column::Floats(weight.clone()),
            );
        }
        if let Some(thermal) = thermal {
            let electric = row(thermal.electric_wh(), number)?;
            if electric.len() != hours.len() {
                return Err(Error::value("operands could not be broadcast together"));
            }
            let power = electric.iter().zip(hours).map(|(e, h)| e / h).collect();
            insert(
                &mut prediction,
                format!("{id}_planned_electric_w"),
                Column::Floats(power),
            );
            let temperature = item(thermal.temperature_c(), number)?;
            insert(
                &mut prediction,
                format!("{id}_room_temperature_c"),
                Column::Floats(column(temperature, slots, 0)?),
            );
        }
    }
    let predictions = frame(&index, prediction)?;
    Ok((solution, predictions))
}

/// `optimization.py:OptimizationSolution`, the series as [`Frame`]s.
///
/// The frames are `PydanticDateTimeDataFrame`s in the reference:
#[derive(Debug, Clone)]
pub struct OptimizationSolution {
    /// `id`.
    pub id: String,
    /// `generated_at`.
    pub generated_at: DateTime,
    /// `comment`.
    pub comment: Option<String>,
    /// `valid_from`.
    pub valid_from: Option<DateTime>,
    /// `valid_until`.
    pub valid_until: Option<DateTime>,
    /// `total_losses_energy_wh`.
    pub total_losses_energy_wh: f64,
    /// `total_revenues_amt`.
    pub total_revenues_amt: f64,
    /// `total_costs_amt`.
    pub total_costs_amt: f64,
    /// `fitness_score`: a set of floats.
    pub fitness_score: Vec<f64>,
    /// `prediction`.
    pub prediction: Frame,
    /// `solution`.
    pub solution: Frame,
}

/// `to_datetime(as_string=True)`: the clock's now as text.
fn now_text() -> Result<String> {
    match to_datetime(&Input::None, &Input::Bool(true), &Input::None, false, false)? {
        Formatted::Text(text) => Ok(text),
        Formatted::Value(dt) => Ok(dt.isoformat('T')?),
    }
}

/// `to_datetime()`: the clock's now.
fn now() -> Result<DateTime> {
    match to_datetime(
        &Input::None,
        &Input::Bool(false),
        &Input::None,
        false,
        false,
    )? {
        Formatted::Value(dt) => Ok(dt),
        Formatted::Text(_) => Err(Error::undefined("to_datetime() returned text")),
    }
}

/// A date-time as a `DateTime` field of a pydantic model holds it:
/// `pendulum_dt.DateTime.instance(dt)`, pendulum's `DateTime.instance(dt, tz=UTC)` of the
/// class of `pydantic_extra_types`.
fn pydantic_datetime(dt: &DateTime) -> Result<DateTime> {
    let mut out = DateTime::instance(dt, Some(&TzArg::Tz(tz::utc())))?;
    out.class = DtClass::Pydantic;
    Ok(out)
}

/// `optimization_solution_of(task, plan, result, breakdown)`.
///
/// # Errors
///
/// Those of [`solution_frames`].
pub fn optimization_solution_of(
    task: &PlanningTask<'_>,
    plan: &Plan,
    result: &SimulationResult,
    breakdown: &ObjectiveBreakdown,
) -> Result<OptimizationSolution> {
    let (solution, prediction) = solution_frames(task, plan, result)?;
    let end = task.grid.slot_start(task.problem.slots() as i64)?;
    Ok(OptimizationSolution {
        id: format!("optimization-ohmrakel42@{}", now_text()?),
        generated_at: pydantic_datetime(&now()?)?,
        comment: Some("OHMRAKEL42 optimization solution.".to_owned()),
        valid_from: Some(pydantic_datetime(&task.grid.start)?),
        valid_until: Some(pydantic_datetime(&end)?),
        total_losses_energy_wh: result.total_losses_wh,
        total_revenues_amt: result.total_revenue_eur,
        total_costs_amt: result.total_cost_eur,
        fitness_score: vec![breakdown.total_eur],
        prediction,
        solution,
    })
}

// ---------------------------------------------------------------- instructions

/// `reserve_slots(problem)`: per battery and slot whether a reserve applies there.
///
/// These are the slots of the reserve windows: the battery has a discharge floor above its
/// minimum SoC (`StorageParams.discharge_floor_pct`).
///
/// # Errors
///
/// Those of the kernel arrays.
pub fn reserve_slots(problem: &PlanningProblem) -> Result<Vec<Vec<bool>>> {
    let floors = &problem
        .kernel_arrays()
        .map_err(|e| Error::of(&e))?
        .storage_floor;
    problem
        .batteries
        .iter()
        .enumerate()
        .map(|(number, unit)| {
            let least = unit.min_soc_pct / 100.0 * unit.capacity_wh;
            Ok(row(floors, number)?
                .iter()
                .map(|&floor| floor > least)
                .collect())
        })
        .collect()
}

/// `simulate(problem, plan, slot_soc_wh=...)` from slot 0.
fn simulated(
    problem: &PlanningProblem,
    plan: &Plan,
    slot_soc_wh: Option<&NdArray<f64>>,
) -> Result<SimulationResult> {
    simulate(problem, plan, 0, None, None, slot_soc_wh).map_err(|e| Error::of(&e))
}

/// `reserve_limited_slots(problem, plan, simulation)`: per battery and slot whether its
/// reserve limits what the battery gives the house.
///
/// Inside a reserve window the simulation stops planned discharge at the reserve. The real
/// battery knows only its minimum SoC: told to discharge for the house, it would go on and
/// spend the reserve on the planned load. Such a slot is one in which the plan lets the
/// battery discharge for the house and the battery starts at or below the reserve, or,
/// started from the planned state of charge, discharges more without its floor (each
/// battery is compared with only its own floor removed). Only for batteries whose executor
/// applies the import threshold (`StorageParams.peak_shaving`). Slots in which the battery
/// exports to the grid keep their instruction.
///
/// # Errors
///
/// Those of the kernel arrays and of the simulation.
pub fn reserve_limited_slots(
    problem: &PlanningProblem,
    plan: &Plan,
    simulation: &SimulationResult,
) -> Result<Vec<Vec<bool>>> {
    let slots = problem.slots();
    let mut limited = vec![vec![false; slots]; problem.batteries.len()];
    let floors = problem
        .kernel_arrays()
        .map_err(|e| Error::of(&e))?
        .storage_floor
        .clone();
    let reserved = reserve_slots(problem)?;
    for (number, unit) in problem.batteries.iter().enumerate() {
        if !unit.peak_shaving {
            continue;
        }
        let discharge = row(&plan.battery_discharge_limit, number)?;
        let export = row(&plan.battery_export, number)?;
        let serves: Vec<bool> = (0..slots)
            .map(|slot| {
                Ok(reserved[number][slot]
                    && *item(discharge, slot)? > 0.0
                    && *item(export, slot)? == 0.0)
            })
            .collect::<Result<_>>()?;
        if !serves.contains(&true) {
            continue;
        }
        let mut args = (**problem).clone();
        args.batteries[number].discharge_floor_pct = None;
        let unfloored = PlanningProblem::new(args).map_err(|e| Error::of(&e))?;
        let without = simulated(&unfloored, plan, Some(&simulation.soc_wh))?;
        let free = row(&without.discharge_raw_wh, number)?;
        let planned = row(&simulation.discharge_raw_wh, number)?;
        let soc = row(&simulation.soc_wh, number)?;
        let floor = row(&floors, number)?;
        for slot in 0..slots {
            let more = *item(free, slot)? > *item(planned, slot)? + 1e-6;
            let at_reserve = *item(soc, slot)? <= *item(floor, slot)? + 1e-6;
            limited[number][slot] = serves[slot] && (more || at_reserve);
        }
    }
    Ok(limited)
}

/// `planned_import_w(problem, plan, simulation)`: the grid import power the plan expects
/// while its devices run, per slot \[W\].
///
/// The mean import of the slot, with two corrections for loads that draw more than their
/// mean of the slot while they run: a vehicle that is full after a part of the slot is
/// counted with its rated charge power at the planned level for the whole slot, and a
/// cycle of an appliance that the plan starts right away in a first slot already running
/// is counted over a whole slot. A corrected slot is taken from the net exchange with the
/// grid. A reserve planned as a margin on the load (`PlanningProblem.load_margin_wh`) is
/// not consumption to expect and is left out.
///
/// # Errors
///
/// Those of the simulation, `IndexError` for a plan with fewer devices than the problem.
pub fn planned_import_w(
    problem: &PlanningProblem,
    plan: &Plan,
    simulation: &SimulationResult,
) -> Result<Vec<f64>> {
    let without_margin;
    let resimulated;
    let (problem, simulation) = if problem.load_margin_wh.is_empty() {
        (problem, simulation)
    } else {
        let mut args = (**problem).clone();
        // `load_wh - load_margin_wh`: both have a value per slot.
        for (load, margin) in args.load_wh.iter_mut().zip(&problem.load_margin_wh) {
            *load -= margin;
        }
        args.load_margin_wh = Vec::new();
        without_margin = PlanningProblem::new(args).map_err(|e| Error::of(&e))?;
        resimulated = simulated(&without_margin, plan, Some(&simulation.soc_wh))?;
        (&without_margin, &resimulated)
    };
    let slots = problem.slots();
    let hours: Vec<f64> = slot_scale(problem)
        .iter()
        .map(|scale| problem.slot_duration_h * scale)
        .collect();
    let at = |values: &[f64], slot: usize| item(values, slot).copied();
    let mean_w: Vec<f64> = (0..slots)
        .map(|slot| Ok(at(&simulation.grid_import_wh, slot)? / hours[slot]))
        .collect::<Result<_>>()?;
    let mut extra_w = vec![0.0; slots];
    let batteries = problem.batteries.len();
    for (index, vehicle) in problem.vehicles.iter().enumerate() {
        let storage = batteries + index;
        let soc = row(&simulation.soc_wh, storage)?;
        let charged = row(&simulation.charge_raw_wh, storage)?;
        let level = row(&plan.vehicle_charge, index)?;
        let full_wh = vehicle.max_soc_pct / 100.0 * vehicle.capacity_wh - 1e-6;
        for slot in 0..slots {
            // `np.append(soc_wh[storage, 1:], final_soc_wh[storage])`.
            let after_wh = if slot + 1 < slots {
                at(soc, slot + 1)?
            } else {
                at(&simulation.final_soc_wh, storage)?
            };
            let charging_w = at(level, slot)? * vehicle.max_charge_power_w;
            let above_mean_w = np::maximum(charging_w - at(charged, slot)? / hours[slot], 0.0);
            extra_w[slot] += if after_wh >= full_wh {
                above_mean_w
            } else {
                0.0
            };
        }
    }
    if slots > 0 && problem.first_slot_fraction < 1.0 {
        for (index, appliance) in problem.appliances.iter().enumerate() {
            let starts_now = row(&plan.appliance_starts, index)?
                .iter()
                .filter(|&&start| start == 0)
                .count();
            let first = appliance.run_energy_wh.first().ok_or_else(|| {
                Error::new(
                    "IndexError",
                    "index 0 is out of bounds for axis 0 with size 0",
                )
            })?;
            let energy_wh = starts_now as f64 * first;
            extra_w[0] += energy_wh / problem.slot_duration_h - energy_wh / hours[0];
        }
    }
    let stored = np::sum_axis0(&simulation.battery_pv_charge_wh);
    (0..slots)
        .map(|slot| {
            let surplus_wh = at(&simulation.grid_export_wh, slot)? + at(&stored, slot)?;
            let net_w = mean_w[slot] - surplus_wh / hours[slot];
            Ok(if extra_w[slot] != 0.0 {
                np::maximum(net_w + extra_w[slot], 0.0)
            } else {
                mean_w[slot]
            })
        })
        .collect()
}

/// `battery_import_thresholds(problem, plan, simulation)`: per battery and slot the grid
/// import above which the battery covers the house \[W\].
///
/// Only for a battery whose executor applies the threshold (`StorageParams.peak_shaving`):
/// the connection limit, and in the slots of a reserve window ([`reserve_slots`]) the
/// import the plan expects ([`planned_import_w`], `reserve_import_threshold_w`). The lower
/// of both applies; `None` where neither does. Where the plan charges the battery from the
/// grid, and while a full charge is held, the reserve sets no threshold.
///
/// # Errors
///
/// Those of [`planned_import_w`] and [`reserve_slots`]; `ValueError` or `OverflowError`
/// for an expected import that is no finite number.
pub fn battery_import_thresholds(
    problem: &PlanningProblem,
    plan: &Plan,
    simulation: &SimulationResult,
) -> Result<Vec<Vec<Option<f64>>>> {
    let expected_w = planned_import_w(problem, plan, simulation)?;
    let reserved = reserve_slots(problem)?;
    let mut thresholds = Vec::with_capacity(problem.batteries.len());
    for (number, unit) in problem.batteries.iter().enumerate() {
        let limit = if unit.peak_shaving {
            problem.grid.import_limit_w
        } else {
            None
        };
        let mut values = Vec::with_capacity(problem.slots());
        for slot in 0..problem.slots() {
            let mut value = limit;
            if unit.peak_shaving
                && reserved[number][slot]
                && *item(row(&plan.battery_grid_charge, number)?, slot)? == 0.0
                && slot as i64 >= unit.full_charge_hold_slots
            {
                let reserve_w =
                    reserve_import_threshold_w(expected_w[slot]).map_err(|e| Error::of(&e))?;
                value = Some(match value {
                    None => reserve_w,
                    Some(limit) => eos_numeric::py::min(limit, reserve_w),
                });
            }
            values.push(value);
        }
        thresholds.push(values);
    }
    Ok(thresholds)
}

/// `battery_instruction_modes(task, plan, index, limited)`: the operation mode and factor
/// per slot of a battery as its instructions carry them.
///
/// The modes of the plan ([`battery_modes`]), with a hold instead of "discharge for the
/// house" where the reserve limits what the battery gives the house
/// ([`reserve_limited_slots`]): the import threshold of the instruction then delivers the
/// planned discharge.
///
/// # Errors
///
/// Those of [`battery_modes`] and [`battery_operation`].
pub fn battery_instruction_modes(
    task: &PlanningTask<'_>,
    plan: &Plan,
    index: usize,
    limited: &[Vec<bool>],
) -> Result<Vec<Mode>> {
    let mut modes = battery_modes(task, plan, index)?;
    let carries_pv_limit = task.search.pv_limitable_of(index);
    let held = limited.get(index).ok_or_else(|| {
        Error::new(
            "IndexError",
            format!(
                "index {index} is out of bounds for axis 0 with size {}",
                limited.len()
            ),
        )
    })?;
    for (slot, _) in held.iter().enumerate().filter(|(_, flag)| **flag) {
        let pv = *item(row(&plan.battery_pv_charge, index)?, slot)?;
        let (mode, factor) = battery_operation(0.0, 0.0, pv, 0.0, carries_pv_limit)?;
        *modes
            .get_mut(slot)
            .ok_or_else(|| Error::new("IndexError", "list assignment index out of range"))? =
            (mode.as_str(), factor);
    }
    Ok(modes)
}

/// `emit` of `energy_management_plan_of`: adds one instruction to the plan.
fn emit(
    plan: &mut Value,
    class: &Arc<ModelClass>,
    resource: &str,
    moment: &DateTime,
    mode: &str,
    factor: f64,
    fields: Vec<(&'static str, Value)>,
) -> Result<()> {
    let mut kwargs = vec![
        ("resource_id", Value::from(resource)),
        ("execution_time", from_datetime(moment.clone())),
        ("actuator_id", Value::from(resource)),
        ("operation_mode_id", Value::from(mode)),
        ("operation_mode_factor", Value::Float(factor)),
    ];
    kwargs.extend(fields);
    let instruction = instantiate(class, kwargs)?;
    Ok(emplan::add_instruction(plan, instruction)?)
}

/// `add` of `energy_management_plan_of`: the instructions of one device, a new one only
/// where the mode, the factor, the PV charge limit or the import threshold changes.
#[allow(clippy::too_many_arguments)]
fn add_instructions(
    plan: &mut Value,
    class: &Arc<ModelClass>,
    resource: &str,
    modes: &[Mode],
    start: &DateTime,
    interval: i64,
    pv_limits: Option<&[f64]>,
    thresholds: Option<&[Option<f64>]>,
) -> Result<()> {
    let mut last: Option<(&str, f64, Option<f64>, Option<f64>)> = None;
    for (slot, &(mode, factor)) in modes.iter().enumerate() {
        let limit = pv_limits
            .map(|limits| item(limits, slot).copied())
            .transpose()?;
        let threshold = match thresholds {
            Some(values) => *item(values, slot)?,
            None => None,
        };
        if last != Some((mode, factor, limit, threshold)) {
            last = Some((mode, factor, limit, threshold));
            let mut fields: Vec<(&'static str, Value)> = Vec::new();
            if let Some(limit) = limit {
                fields.push(("pv_charge_limit_w", Value::Float(limit)));
            }
            if thresholds.is_some() {
                fields.push((
                    "peak_shaving_threshold_w",
                    threshold.map_or(Value::None, Value::Float),
                ));
            }
            let moment = add_seconds(start, interval * slot as i64)?;
            emit(plan, class, resource, &moment, mode, factor, fields)?;
        }
    }
    Ok(())
}

/// `energy_management_plan_of(task, plan, simulation)`: the plan as instructions, a new
/// one only where one of its values changes; the model `EnergyManagementPlan` of
/// `eos-emplan`. `simulation` is the simulation of the plan; `None` simulates it.
///
/// A battery with a reserve whose executor applies the import threshold
/// (`adapter_supports_peak_shaving`) gets, inside its reserve windows, the grid import the
/// plan expects as that threshold ([`battery_import_thresholds`]), and a hold instead of
/// "discharge for the house" where the reserve limits what the battery gives the house
/// ([`battery_instruction_modes`]). The control values of the plan and the series of the
/// solution stay as simulated.
///
/// # Errors
///
/// Those of the modes, the simulation, the date-times and the models.
pub fn energy_management_plan_of(
    task: &PlanningTask<'_>,
    plan: &Plan,
    simulation: Option<&SimulationResult>,
) -> Result<Value> {
    let start = &task.grid.start;
    let interval = task.grid.interval_seconds;
    let mut result = instantiate(
        emplan::energy_management_plan(),
        vec![
            (
                "id",
                Value::from(format!("plan-ohmrakel42@{}", now_text()?)),
            ),
            ("generated_at", from_datetime(now()?)),
            ("instructions", Value::List(Vec::new())),
            ("comment", Value::from("OHMRAKEL42 energy management plan.")),
        ],
    )?;
    let own;
    let simulation = match simulation {
        Some(simulation) => simulation,
        None => {
            own = simulated(&task.problem, plan, None)?;
            &own
        }
    };
    let limited = reserve_limited_slots(&task.problem, plan, simulation)?;
    let import_thresholds = battery_import_thresholds(&task.problem, plan, simulation)?;
    for (number, device) in task.battery_ids.iter().enumerate() {
        let modes = battery_instruction_modes(task, plan, number, &limited)?;
        let pv_limits = pv_charge_limits_w(task, plan, number)?;
        add_instructions(
            &mut result,
            frbc::frbc_instruction(),
            device,
            &modes,
            start,
            interval,
            pv_limits.as_deref(),
            Some(item(&import_thresholds, number)?),
        )?;
    }
    for (number, device) in task.vehicle_ids.iter().enumerate() {
        add_instructions(
            &mut result,
            frbc::frbc_instruction(),
            device,
            &vehicle_modes(plan, number)?,
            start,
            interval,
            None,
            None,
        )?;
    }
    let off = ApplianceOperationMode::Off.as_str();
    let run = ApplianceOperationMode::Run.as_str();
    let ddbc_class = ddbc::ddbc_instruction();
    for (number, device) in task.appliance_ids.iter().enumerate() {
        if task.appliance_inputs.is_empty() {
            let modes = appliance_modes(&appliance_running(task, plan, number)?);
            add_instructions(
                &mut result,
                ddbc_class,
                device,
                &modes,
                start,
                interval,
                None,
                None,
            )?;
            continue;
        }
        let periods = appliance_periods(task, plan, number)?;
        let waits = match periods.first() {
            None => true,
            Some((begin, _)) => begin.timestamp()? > task.grid.observation.timestamp()?,
        };
        if waits {
            emit(&mut result, ddbc_class, device, start, off, 1.0, Vec::new())?;
        }
        for (begin, end) in &periods {
            emit(&mut result, ddbc_class, device, begin, run, 1.0, Vec::new())?;
            if end.timestamp()?
                < task
                    .grid
                    .slot_start(task.problem.slots() as i64)?
                    .timestamp()?
            {
                emit(&mut result, ddbc_class, device, end, off, 1.0, Vec::new())?;
            }
        }
    }
    let empty =
        matches!(attribute(&result, "instructions")?, Value::List(items) if items.is_empty());
    if empty {
        eos_pydantic::model::setattr(&mut result, "valid_from", from_datetime(start.clone()))?;
    }
    let end = task.grid.slot_start(task.problem.slots() as i64)?;
    eos_pydantic::model::setattr(&mut result, "valid_until", from_datetime(end))?;
    Ok(result)
}

// ---------------------------------------------------------------- thermal plans

/// `max(a, b)` of Python.
fn py_max(a: f64, b: f64) -> f64 {
    eos_numeric::py::max(a, b)
}

/// `min(a, b)` of Python.
fn py_min(a: f64, b: f64) -> f64 {
    eos_numeric::py::min(a, b)
}

/// `thermal_plans_of(task, plan, result, ttl_seconds)`: one `ThermalPlan` (the model of
/// `eos-thermal`) per heat source.
///
/// # Errors
///
/// Those of the date-times, the thermal device and the models.
pub fn thermal_plans_of(
    task: &PlanningTask<'_>,
    plan: &Plan,
    result: &SimulationResult,
    ttl_seconds: i64,
) -> Result<Vec<Value>> {
    let Some(thermal) = result.thermal.as_ref() else {
        return Ok(Vec::new());
    };
    let now = &task.grid.observation;
    let slots = task.problem.slots();
    let mut plans = Vec::new();
    for (number, info) in task.thermal.iter().enumerate() {
        let params = &info.params;
        let room = column(item(thermal.temperature_c(), number)?, slots + 1, 0)?;
        let tiered = params.tiered();
        let protection = params.protection_min_c();
        let frost = params.defrost_rate_per_hour().is_some();
        let heat_plan = if frost {
            Some(row(&plan.thermal_heat_w, number)?)
        } else {
            None
        };
        let mut intervals = Vec::new();
        let mut last_end = None;
        for slot in 0..slots {
            let defrost = match heat_plan {
                None => None,
                Some(heat) => params.defrost_at(slot, *item(heat, slot)?)?,
            };
            let band = item(&info.bands, slot)?;
            let next_slot = (slot + 1).min(slots - 1);
            let following = item(&info.bands, next_slot)?;
            let barred = params.heat_range_w(slot)?.is_none();
            let current_protection = *item(protection, slot)?;
            let mut target_min = following.min_temperature_c;
            let mut floor = band.min_temperature_c;
            let (here, after) = (*item(&room, slot)?, *item(&room, slot + 1)?);
            if tiered {
                target_min = *item(protection, next_slot)?;
                let planned_low = py_min(here, after);
                floor = py_max(
                    current_protection,
                    py_min(floor, planned_low - PLAN_MARGIN_K),
                );
            }
            let mut target = py_min(after, following.max_temperature_c);
            if !barred {
                target = py_max(py_max(target, target_min), current_protection);
            }
            let start = task.grid.slot_start(slot as i64)?;
            let end = task.grid.slot_start(slot as i64 + 1)?;
            let optional = |value: Option<f64>| value.map_or(Value::None, Value::Float);
            intervals.push(instantiate(
                temperature_interval(),
                vec![
                    ("min_temperature_c", Value::Float(py_min(floor, target))),
                    ("target_temperature_c", Value::Float(target)),
                    (
                        "max_temperature_c",
                        Value::Float(py_max(band.max_temperature_c, target)),
                    ),
                    ("start_datetime", from_datetime(start)),
                    ("end_datetime", from_datetime(end.clone())),
                    ("heating_allowed", Value::Bool(!barred)),
                    ("defrost_rate_per_run_hour", optional(defrost.map(|d| d.0))),
                    ("defrost_extra_electric_w", optional(defrost.map(|d| d.1))),
                    ("defrost_probability", optional(defrost.map(|d| d.2))),
                ],
            )?);
            last_end = Some(end);
        }
        let Some(last_end) = last_end else {
            return Err(Error::new("IndexError", "list index out of range"));
        };
        let lease_end = add_seconds(now, ttl_seconds)?;
        let valid_until = if last_end.py_cmp(&lease_end)? == std::cmp::Ordering::Less {
            last_end
        } else {
            lease_end
        };
        plans.push(instantiate(
            thermal_plan(),
            vec![
                ("zone_id", Value::from(info.zone_id.as_str())),
                (
                    "plan_id",
                    Value::from(format!("{}@{}", info.source_id, now.to_iso8601_string()?)),
                ),
                ("source", Value::from(PLAN_SOURCE)),
                ("revision", Value::from(0_i64)),
                ("basis_control_revision", Value::from(0_i64)),
                ("issued_at", from_datetime(now.clone())),
                ("valid_until", from_datetime(valid_until)),
                ("intervals", Value::Tuple(intervals)),
                (
                    "defrost_flags",
                    Value::Tuple(
                        params
                            .defrost_flags()
                            .iter()
                            .map(|f| Value::from(f.as_str()))
                            .collect(),
                    ),
                ),
            ],
        )?);
    }
    Ok(plans)
}

// ---------------------------------------------------------------- reading a plan back

fn by_id<'v, T>(entries: &'v [(String, T)], id: &str) -> Result<&'v T> {
    entries
        .iter()
        .find(|(key, _)| key == id)
        .map(|(_, value)| value)
        .ok_or_else(|| Error::key(id))
}

fn plan_from_modes(
    task: &PlanningTask<'_>,
    battery_modes: &[(String, Vec<(String, f64)>)],
    vehicle_modes: &[(String, Vec<(String, f64)>)],
    starts_by_id: &[(String, Vec<i64>)],
    heat: &[(String, Vec<f64>)],
    pv_limits_by_id: &[(String, Vec<f64>)],
) -> Result<Plan> {
    let mut plan = Plan::idle(&task.problem)?;
    for (number, device) in task.battery_ids.iter().enumerate() {
        for (slot, (mode, factor)) in by_id(battery_modes, device)?.iter().enumerate() {
            let (g, d, p, e) = battery_controls(mode, *factor)?;
            for (array, value) in [
                (&mut plan.battery_grid_charge, g),
                (&mut plan.battery_discharge_limit, d),
                (&mut plan.battery_pv_charge, p),
                (&mut plan.battery_export, e),
            ] {
                let cells = row_mut(array, number)?;
                let len = cells.len();
                *cells.get_mut(slot).ok_or_else(|| {
                    Error::new(
                        "IndexError",
                        format!("index {slot} is out of bounds for axis 1 with size {len}"),
                    )
                })? = value;
            }
        }
        let rated_w = item(&task.problem.batteries, number)?.max_charge_power_w;
        if let Some((_, limits)) = pv_limits_by_id.iter().find(|(id, _)| id == device)
            && rated_w > 0.0
        {
            let cells = row_mut(&mut plan.battery_pv_charge, number)?;
            if limits.len() != cells.len() {
                return Err(Error::new(
                    "IndexError",
                    format!(
                        "boolean index did not match indexed array along axis 1; size of axis \
                         is {} but size of corresponding boolean axis is {}",
                        cells.len(),
                        limits.len()
                    ),
                ));
            }
            for (cell, limit) in cells.iter_mut().zip(limits) {
                let ceiling = limit / rated_w;
                // Without a limit the operation mode alone counts.
                if !ceiling.is_nan() {
                    *cell = ceiling;
                }
            }
        }
    }
    for (number, device) in task.vehicle_ids.iter().enumerate() {
        for (slot, (mode, factor)) in by_id(vehicle_modes, device)?.iter().enumerate() {
            let level = vehicle_level(mode, *factor)?;
            let cells = row_mut(&mut plan.vehicle_charge, number)?;
            let len = cells.len();
            *cells.get_mut(slot).ok_or_else(|| {
                Error::new(
                    "IndexError",
                    format!("index {slot} is out of bounds for axis 1 with size {len}"),
                )
            })? = level;
        }
    }
    for (number, device) in task.appliance_ids.iter().enumerate() {
        let starts = by_id(starts_by_id, device)?;
        let cells = row_mut(&mut plan.appliance_starts, number)?;
        cells.iter_mut().for_each(|c| *c = -1);
        if starts.len() > cells.len() {
            return Err(Error::value(format!(
                "Appliance {device} has more runs than planned cycles."
            )));
        }
        cells[..starts.len()].copy_from_slice(starts);
    }
    for (number, info) in task.thermal.iter().enumerate() {
        let values = by_id(heat, &info.source_id)?;
        let cells = row_mut(&mut plan.thermal_heat_w, number)?;
        if values.len() != cells.len() {
            return Err(Error::value(format!(
                "could not broadcast input array from shape ({},) into shape ({},)",
                values.len(),
                cells.len()
            )));
        }
        cells.copy_from_slice(values);
    }
    Ok(plan)
}

/// `plan_from_frames(task, solution, prediction)`: the plan read back from the solution
/// frame (and the planned heat of the prediction frame).
///
/// # Errors
///
/// `ValueError` where not exactly one mode is active, `KeyError` for a missing column.
pub fn plan_from_frames(
    task: &PlanningTask<'_>,
    solution: &Frame,
    prediction: Option<&Frame>,
) -> Result<Plan> {
    let slots = task.problem.slots();
    let modes_of = |device: &str| -> Result<Vec<(String, f64)>> {
        let names = battery_mode_names();
        let mut columns = Vec::new();
        for name in &names {
            let lower = name.to_lowercase();
            columns.push((
                *name,
                solution.floats(&format!("{device}_{lower}_op_factor"))?,
                solution.floats(&format!("{device}_{lower}_op_mode"))?,
            ));
        }
        (0..slots)
            .map(|slot| {
                let active: Vec<(String, f64)> = columns
                    .iter()
                    .filter(|(_, _, flags)| flags.get(slot) == Some(&1.0))
                    .map(|(name, factors, _)| {
                        (
                            (*name).to_owned(),
                            factors.get(slot).copied().unwrap_or(f64::NAN),
                        )
                    })
                    .collect();
                match active.as_slice() {
                    [one] => Ok(one.clone()),
                    _ => Err(Error::value(format!(
                        "{device}, slot {slot}: exactly one operation mode must be active."
                    ))),
                }
            })
            .collect()
    };
    let mut starts_by_id = Vec::new();
    for (number, device) in task.appliance_ids.iter().enumerate() {
        let flags = solution.floats(&format!("{device}_run_op_mode"))?;
        let running: Vec<bool> = flags.iter().map(|&f| f == 1.0).collect();
        starts_by_id.push((
            device.clone(),
            appliance_starts_from_running(task, number, &running)?,
        ));
    }
    let mut heat = Vec::new();
    for info in &task.thermal {
        let Some(prediction) = prediction else {
            return Err(Error::value(
                "The prediction frame carries the planned heat of the heat sources.",
            ));
        };
        heat.push((
            info.source_id.clone(),
            prediction.floats(&format!("{}_planned_heat_w", info.source_id))?,
        ));
    }
    // The arguments of `_plan_from_modes` in their order: the modes of the batteries, of
    // the vehicles, then the PV charge limits.
    let mut batteries = Vec::new();
    for device in &task.battery_ids {
        batteries.push((device.clone(), modes_of(device)?));
    }
    let mut vehicles = Vec::new();
    for device in &task.vehicle_ids {
        vehicles.push((device.clone(), modes_of(device)?));
    }
    let mut pv_limits = Vec::new();
    for device in &task.battery_ids {
        let name = format!("{device}_pv_charge_limit_w");
        if solution.column(&name).is_some() {
            pv_limits.push((device.clone(), solution.floats(&name)?));
        }
    }
    plan_from_modes(
        task,
        &batteries,
        &vehicles,
        &starts_by_id,
        &heat,
        &pv_limits,
    )
}

/// An attribute of an instruction model.
fn attribute(instruction: &Value, name: &str) -> Result<Value> {
    match instruction {
        Value::Model(model) => Ok(eos_coremodel::pydantic::getattr(model, name)?),
        _ => Err(Error::new(
            "AttributeError",
            format!("object has no attribute '{name}'"),
        )),
    }
}

/// `plan_from_instructions(task, instructions, heat)`: the plan read back from the
/// instructions, the last one at or before a slot holds.
///
/// # Errors
///
/// `ValueError` for a device without instructions or without one at the start.
pub fn plan_from_instructions(
    task: &PlanningTask<'_>,
    instructions: &Value,
    heat: Option<&[(String, Vec<f64>)]>,
) -> Result<Plan> {
    let slots = task.problem.slots();
    let mut starts = (0..slots)
        .map(|slot| Ok(task.grid.slot_start(slot as i64)?.timestamp()?))
        .collect::<Result<Vec<f64>>>()?;
    if !starts.is_empty() && task.grid.first_slot_fraction()? < 1.0 {
        starts[0] = task.grid.observation.timestamp()?;
    }
    let Value::List(items) = attribute(instructions, "instructions")? else {
        return Err(Error::new("TypeError", "instructions is no list"));
    };
    let frbc_class = frbc::frbc_instruction();
    let ddbc_class = ddbc::ddbc_instruction();
    // `own_instructions(device)`: the instructions of a device with their times, in order.
    let own_instructions = |device: &str| -> Result<Vec<(f64, &Value)>> {
        let mut own: Vec<(f64, &Value)> = Vec::new();
        for instruction in &items {
            if matches!(attribute(instruction, "resource_id")?, Value::Str(id) if id == device) {
                let time = attribute(instruction, "execution_time")?;
                let moment = eos_pydantic_time::objects::as_datetime(&time)
                    .ok_or_else(|| Error::new("AttributeError", "no execution_time"))?;
                own.push((moment.timestamp()?, instruction));
            }
        }
        own.sort_by(|a, b| a.0.partial_cmp(&b.0).unwrap_or(std::cmp::Ordering::Equal));
        Ok(own)
    };
    let mode_of = |instruction: &Value| -> Result<String> {
        Ok(match attribute(instruction, "operation_mode_id")? {
            Value::Str(text) => text,
            Value::Enum(member) => member.value().as_str_like().unwrap_or_default().to_owned(),
            other => other.repr(),
        })
    };
    // `active_per_slot(device)`: the instruction that holds at the start of each slot.
    let active_per_slot = |device: &str| -> Result<Vec<&Value>> {
        let own = own_instructions(device)?;
        if own.is_empty() {
            return Err(Error::value(format!(
                "The plan has no instruction for {device}."
            )));
        }
        let mut active = Vec::new();
        for &moment in &starts {
            let Some(&(_, chosen)) = own.iter().rev().find(|(time, _)| *time <= moment + 1e-6)
            else {
                return Err(Error::value(format!(
                    "No instruction for {device} at the start of the plan."
                )));
            };
            let known = match chosen {
                Value::Model(model) => {
                    Arc::ptr_eq(&model.class, frbc_class) || Arc::ptr_eq(&model.class, ddbc_class)
                }
                _ => false,
            };
            if !known {
                return Err(Error::value(format!(
                    "Unexpected instruction type for {device}."
                )));
            }
            active.push(chosen);
        }
        Ok(active)
    };
    let per_slot = |device: &str| -> Result<Vec<(String, f64)>> {
        active_per_slot(device)?
            .into_iter()
            .map(|chosen| {
                let factor = match attribute(chosen, "operation_mode_factor")? {
                    Value::Float(f) => f,
                    Value::Int(i) => i.to_f64().unwrap_or(f64::NAN),
                    _ => {
                        return Err(Error::new(
                            "TypeError",
                            "operation_mode_factor is no number",
                        ));
                    }
                };
                Ok((mode_of(chosen)?, factor))
            })
            .collect()
    };
    let mut pv_limits = Vec::new();
    for device in &task.battery_ids {
        let mut limits = Vec::new();
        for chosen in active_per_slot(device)? {
            // `getattr(one, "pv_charge_limit_w", None)`: an instruction of an appliance has
            // none.
            let is_frbc =
                matches!(chosen, Value::Model(model) if Arc::ptr_eq(&model.class, frbc_class));
            limits.push(if is_frbc {
                match attribute(chosen, "pv_charge_limit_w")? {
                    Value::Float(limit) => limit,
                    Value::Int(limit) => limit.to_f64().unwrap_or(f64::NAN),
                    _ => f64::NAN,
                }
            } else {
                f64::NAN
            });
        }
        pv_limits.push((device.clone(), limits));
    }
    let heat_by_id: Vec<(String, Vec<f64>)> = task
        .thermal
        .iter()
        .map(|info| {
            let values = heat
                .and_then(|heat| heat.iter().find(|(id, _)| *id == info.source_id))
                .map_or_else(|| vec![0.0; slots], |(_, values)| values.clone());
            (info.source_id.clone(), values)
        })
        .collect();
    let mut batteries = Vec::new();
    for device in &task.battery_ids {
        batteries.push((device.clone(), per_slot(device)?));
    }
    let mut vehicles = Vec::new();
    for device in &task.vehicle_ids {
        vehicles.push((device.clone(), per_slot(device)?));
    }
    let run = ApplianceOperationMode::Run.as_str();
    let mut starts_by_id = Vec::new();
    for (number, device) in task.appliance_ids.iter().enumerate() {
        let cycle_starts = if task.appliance_inputs.is_empty() {
            let running: Vec<bool> = per_slot(device)?
                .iter()
                .map(|(mode, _)| mode == run)
                .collect();
            appliance_starts_from_running(task, number, &running)?
        } else {
            let own = own_instructions(device)?;
            let horizon_end = task.grid.slot_start(slots as i64)?.timestamp()?;
            let mut periods = Vec::new();
            for (position, (begin, instruction)) in own.iter().enumerate() {
                let end = own.get(position + 1).map_or(horizon_end, |(time, _)| *time);
                if mode_of(instruction)? == run {
                    periods.push((*begin, end));
                }
            }
            appliance_starts_from_periods(task, number, &periods)?
        };
        starts_by_id.push((device.clone(), cycle_starts));
    }
    plan_from_modes(
        task,
        &batteries,
        &vehicles,
        &starts_by_id,
        &heat_by_id,
        &pv_limits,
    )
}

// ---------------------------------------------------------------- all representations

/// `vehicle_target_warnings(task, result)`: a warning for each vehicle whose charge
/// target the plan does not reach.
///
/// # Errors
///
/// Those of the date-times.
pub fn vehicle_target_warnings(
    task: &PlanningTask<'_>,
    result: &SimulationResult,
) -> Result<Vec<PlanningWarning>> {
    let mut warnings = Vec::new();
    let targets = &task.objective.vehicle_targets;
    for (index, vehicle_id) in task.vehicle_ids.iter().enumerate() {
        let target = targets.get(index).and_then(Option::as_ref);
        let unit = item(&task.problem.vehicles, index)?;
        let Some(target) = target else { continue };
        if target.target_soc_pct <= unit.initial_soc_pct {
            continue;
        }
        let series = row(&result.vehicle_soc_pct, index)?;
        let at = target.deadline_slot.and_then(|deadline| {
            let offset = deadline.checked_sub(result.start_slot as i64)?;
            (offset >= 0 && (offset as usize) < series.len()).then_some((deadline, offset as usize))
        });
        let (reached, when) = if let Some((deadline, offset)) = at {
            let moment = task.grid.slot_start(deadline)?;
            (series[offset], format!("by {}", moment.str()?))
        } else {
            let wh = *item(&result.final_soc_wh, task.battery_ids.len() + index)?;
            (
                wh / unit.capacity_wh * 100.0,
                "by the end of the horizon".to_owned(),
            )
        };
        let shortfall = target.target_soc_pct - reached;
        if shortfall > VEHICLE_TARGET_TOLERANCE_PCT {
            warnings.push(PlanningWarning::new(
                VEHICLE_TARGET_UNREACHABLE,
                format!(
                    "The target of {vehicle_id} ({} %) is not reached {when}: the plan charges as \
                     much as possible and reaches {} % (short by {} percentage points).",
                    float_fixed(target.target_soc_pct, 1),
                    float_fixed(reached, 1),
                    float_fixed(shortfall, 1)
                ),
                vec![vehicle_id.clone()],
            ));
        }
    }
    Ok(warnings)
}

/// `np.interp(x, xp, fp)`, refused where numpy raises.
fn interp(x: f64, xp: &[f64], fp: &[f64]) -> Result<f64> {
    if xp.is_empty() {
        return Err(Error::value("array of sample points is empty"));
    }
    if xp.len() != fp.len() {
        return Err(Error::value("fp and xp are not of the same length."));
    }
    Ok(eos_numeric::np::interp(x, xp, fp))
}

fn diff(values: &[f64]) -> Vec<f64> {
    values.windows(2).map(|pair| pair[1] - pair[0]).collect()
}

/// `terminal_value_of(task, breakdown, terminal_energy_wh, curve)`: the report of the
/// valuation of the battery energy at the control end and the tail after it, `None`
/// without a battery. A `TerminalValueReport` model.
///
/// # Errors
///
/// Those of the tail plan and the models.
pub fn terminal_value_of(
    task: &PlanningTask<'_>,
    breakdown: &ObjectiveBreakdown,
    terminal_energy_wh: f64,
    curve: Option<&ValueCurve>,
) -> Result<Option<Value>> {
    if task.battery_ids.is_empty() {
        return Ok(None);
    }
    let mode = task.objective.terminal_value.mode.as_str();
    let slot_h = task.grid.slot_duration_h();
    let control_hours = task.problem.slots() as f64 * slot_h;
    let requested = task.grid.configured_tail_slots as f64 * slot_h;
    let effective = task.forecasts.tail_slots() as f64 * slot_h;
    let mut value_curve = Value::None;
    let mut operating = None;
    let mut continuation = None;
    let mut plan = Vec::new();
    let mut diagnostics = Value::None;
    if let Some(curve) = curve.filter(|curve| !curve.empty()) {
        let widths = diff(&curve.energy_wh);
        let steps: Vec<f64> = diff(&curve.value_eur).iter().map(|v| 1000.0 * v).collect();
        if widths.len() != steps.len() {
            return Err(Error::value("operands could not be broadcast together"));
        }
        let marginal: Vec<f64> = steps
            .iter()
            .zip(&widths)
            .map(|(s, w)| if *w > 0.0 { s / w } else { 0.0 })
            .collect();
        value_curve = instantiate(
            terminal_value_curve_report(),
            vec![
                ("energy_wh", floats(&curve.energy_wh)),
                ("value_euro", floats(&curve.value_eur)),
                ("operating_value_euro", floats(&curve.operating_eur)),
                ("continuation_value_euro", floats(&curve.continuation_eur)),
                ("marginal_euro_per_kwh", floats(&marginal)),
                ("residual_energy_wh", Value::Float(curve.residual_energy_wh)),
                (
                    "window_slots",
                    Value::from(task.objective.terminal_value.window_slots),
                ),
            ],
        )?;
        if !curve.operating_eur.is_empty() {
            operating = Some(interp(
                terminal_energy_wh,
                &curve.energy_wh,
                &curve.operating_eur,
            )?);
        }
        if !curve.continuation_eur.is_empty() {
            continuation = Some(interp(
                terminal_energy_wh,
                &curve.energy_wh,
                &curve.continuation_eur,
            )?);
        }
        plan = tail_plan(curve, terminal_energy_wh, control_hours)?
            .iter()
            .map(tail_plan_slot_value)
            .collect::<Result<Vec<_>>>()?;
        diagnostics = match tail_diagnostics(curve)? {
            Some(d) => tail_diagnostics_value(&d)?,
            None => Value::None,
        };
    }
    let mut reasons = Vec::new();
    let joined = task.forecasts.tail_limited_by.join(", ");
    let cause = if joined.is_empty() {
        "prediction.hours".to_owned()
    } else {
        joined
    };
    if requested <= 0.0 {
        reasons.push("No tail requested (tail_horizon_hours is 0).".to_owned());
    } else if effective <= 0.0 {
        reasons.push(format!(
            "No tail: the forecasts end with the control horizon (requested {} h, limited by \
             {cause}); the continuation value starts there.",
            format_g(requested)
        ));
    } else if effective < requested {
        reasons.push(format!(
            "Tail shortened: requested {} h, effective {} h (limited by {cause}); the \
             continuation value starts at the tail end.",
            format_g(requested),
            format_g(effective)
        ));
    }
    let continuation_curve = if mode == "AUTO" && operating.is_none() {
        value_curve.clone()
    } else {
        Value::None
    };
    let report = instantiate(
        terminal_value_report(),
        vec![
            ("control_horizon_hours", Value::Float(control_hours)),
            ("requested_tail_hours", Value::Float(requested)),
            ("effective_tail_hours", Value::Float(effective)),
            ("tail_end_hour", Value::Float(control_hours + effective)),
            ("continuation_mode", Value::from(mode)),
            (
                "mode",
                Value::from(if operating.is_some() { "TAIL" } else { mode }),
            ),
            ("curve", value_curve),
            ("continuation_curve", continuation_curve),
            (
                "tail_operating_euro",
                Value::Float(operating.unwrap_or(0.0)),
            ),
            (
                "continuation_value_euro",
                Value::Float(continuation.unwrap_or(0.0)),
            ),
            ("battery_energy_wh", Value::Float(terminal_energy_wh)),
            ("credited_euro", Value::Float(breakdown.terminal_value_eur)),
            ("tail_diagnostics", diagnostics),
            ("tail_plan", Value::List(plan)),
            ("reason", Value::from(reasons.join(" "))),
        ],
    )?;
    Ok(Some(report))
}

/// `solution.py:PlanningOutcome`: everything one planning produces, ready to publish.
pub type PlanningOutcome<'a> = Outcome<PlanningTask<'a>>;

/// A complete outcome parameterized by the task retained by the caller.
pub struct Outcome<T> {
    /// `task`.
    pub task: T,
    /// `plan`: the best plan.
    pub plan: Plan,
    /// `result`: its simulation.
    pub result: SimulationResult,
    /// `breakdown`: its objective.
    pub breakdown: ObjectiveBreakdown,
    /// `solution`: the native solution, an `Ohmrakel42Solution` model.
    pub solution: Value,
    /// `optimization_solution`: the series per slot.
    pub optimization_solution: OptimizationSolution,
    /// `energy_management_plan`: the instructions, an `EnergyManagementPlan` model.
    pub energy_management_plan: Value,
    /// `thermal_plans`: one `ThermalPlan` model per heat source.
    pub thermal_plans: Vec<Value>,
}

/// The `statistics` of the solution: a dict of the search effort.
pub type Statistics = Vec<(String, Value)>;

/// The arguments of [`build_outcome`] besides the task, the plan and its result.
pub struct OutcomeParts {
    /// `breakdown`: the objective of the plan.
    pub breakdown: ObjectiveBreakdown,
    /// `start_breakdown`: the objective of the start plan.
    pub start_breakdown: ObjectiveBreakdown,
    /// `statistics`.
    pub statistics: Statistics,
    /// `warm_started`.
    pub warm_started: bool,
    /// `terminal_value`: a `TerminalValueReport` model or `None`.
    pub terminal_value: Option<Value>,
    /// `plan_ttl_seconds`.
    pub plan_ttl_seconds: i64,
}

/// `build_outcome(task, plan, result, breakdown, start_breakdown, statistics, ...)`: the
/// solution, the series, the instructions and the thermal plans of a plan.
///
/// # Errors
///
/// Those of the representations, for example a control no operation mode carries.
pub fn build_outcome<'a>(
    task: PlanningTask<'a>,
    plan: Plan,
    result: SimulationResult,
    parts: OutcomeParts,
) -> Result<PlanningOutcome<'a>> {
    let b = &parts.breakdown;
    let mut objective: Vec<(&str, f64)> = vec![
        ("balance_eur", b.balance_eur),
        ("terminal_value_eur", b.terminal_value_eur),
        ("vehicle_target_penalty_eur", b.vehicle_target_penalty_eur),
        ("vehicle_value_eur", b.vehicle_value_eur),
        ("full_charge_penalty_eur", b.full_charge_penalty_eur),
        ("ac_break_even_penalty_eur", b.ac_break_even_penalty_eur),
        ("import_limit_penalty_eur", b.import_limit_penalty_eur),
        ("comfort_penalty_eur", b.comfort_penalty_eur),
        ("protection_penalty_eur", b.protection_penalty_eur),
        ("heat_terminal_eur", b.heat_terminal_eur),
        ("total_eur", b.total_eur),
    ];
    if task.objective.reserve_targets.iter().any(Option::is_some) {
        objective.push(("reserve_penalty_eur", b.reserve_penalty_eur));
    }
    let optimization_solution = optimization_solution_of(&task, &plan, &result, b)?;
    let instructions = energy_management_plan_of(&task, &plan, Some(&result))?;
    let thermal = thermal_plans_of(&task, &plan, &result, parts.plan_ttl_seconds)?;
    let mut grid_charge_limit: Vec<(String, f64)> = Vec::new();
    for inverter in &task.problem.inverters {
        if let (Some(battery), Some(power)) =
            (inverter.battery_index, inverter.max_ac_charge_power_w)
        {
            let id = item(&task.battery_ids, battery)?.clone();
            insert(
                &mut grid_charge_limit,
                id,
                power * inverter.ac_to_dc_efficiency,
            );
        }
    }
    let mut limits = Vec::new();
    let ids = task.battery_ids.iter().chain(&task.vehicle_ids);
    let storages = task.problem.batteries.iter().chain(&task.problem.vehicles);
    for (device_id, storage) in ids.zip(storages) {
        let grid_limit = grid_charge_limit
            .iter()
            .find(|(id, _)| id == device_id)
            .map_or(Value::None, |(_, limit)| Value::Float(*limit));
        let limit = instantiate(
            storage_control_limits(),
            vec![
                ("capacity_wh", Value::Float(storage.capacity_wh)),
                (
                    "initial_soc_percentage",
                    Value::Float(storage.initial_soc_pct),
                ),
                ("min_soc_percentage", Value::Float(storage.min_soc_pct)),
                (
                    "max_charge_power_w",
                    Value::Float(storage.max_charge_power_w),
                ),
                (
                    "max_discharge_power_w",
                    Value::Float(if storage.is_vehicle {
                        0.0
                    } else {
                        storage.max_discharge_power_w
                    }),
                ),
                ("max_grid_charge_power_dc_w", grid_limit),
                (
                    "discharging_efficiency",
                    Value::Float(storage.discharging_efficiency),
                ),
            ],
        )?;
        insert(&mut limits, device_id.clone(), limit);
    }
    let controls = controls_of(&task, &plan)?
        .into_iter()
        .map(|(key, values)| (key, floats(&values)))
        .collect();
    let mut warnings = task.warnings.clone();
    warnings.extend(vehicle_target_warnings(&task, &result)?);
    let instructions_id = attribute(&instructions, "id")?;
    let thermal_ids: Vec<String> = task
        .thermal
        .iter()
        .map(|info| info.source_id.clone())
        .collect();
    let solution = instantiate(
        ohmrakel42_solution(),
        vec![
            ("id", Value::from(format!("ohmrakel42@{}", now_text()?))),
            ("generated_at", from_datetime(now()?)),
            ("start_datetime", from_datetime(task.grid.start.clone())),
            (
                "observation_datetime",
                from_datetime(task.grid.observation.clone()),
            ),
            ("interval_seconds", Value::from(task.grid.interval_seconds)),
            (
                "first_slot_fraction",
                Value::Float(task.grid.first_slot_fraction()?),
            ),
            ("battery_ids", strings(&task.battery_ids)),
            ("vehicle_ids", strings(&task.vehicle_ids)),
            ("appliance_ids", strings(&task.appliance_ids)),
            ("thermal_ids", strings(&thermal_ids)),
            ("energy_management_plan_id", instructions_id),
            (
                "optimization_solution_id",
                Value::from(optimization_solution.id.as_str()),
            ),
            ("storage_limits", dict(limits)),
            ("controls", dict(controls)),
            (
                "objective",
                dict(
                    objective
                        .into_iter()
                        .map(|(k, v)| (k.to_owned(), Value::Float(v)))
                        .collect(),
                ),
            ),
            (
                "start_objective_eur",
                Value::Float(parts.start_breakdown.total_eur),
            ),
            ("statistics", dict(parts.statistics)),
            ("warm_started", Value::Bool(parts.warm_started)),
            (
                "terminal_value",
                parts.terminal_value.unwrap_or(Value::None),
            ),
            (
                "warnings",
                Value::List(
                    warnings
                        .iter()
                        .map(warning_value)
                        .collect::<Result<Vec<_>>>()?,
                ),
            ),
        ],
    )?;
    Ok(PlanningOutcome {
        task,
        plan,
        result,
        breakdown: parts.breakdown,
        solution,
        optimization_solution,
        energy_management_plan: instructions,
        thermal_plans: thermal,
    })
}

/// `model.model_dump(mode="json")` of a model of the outcome.
///
/// # Errors
///
/// The errors of the dump.
pub fn json_dump(instance: &Value) -> Result<Value> {
    Ok(model_dump(
        instance,
        &DumpArgs {
            json_mode: true,
            ..DumpArgs::default()
        },
    )?)
}

impl Frame {
    /// JSON form of `PydanticDateTimeDataFrame.from_dataframe` for the optimizer's columns.
    ///
    /// # Errors
    /// A column of the wrong length, or a timestamp outside the calendar.
    pub fn as_json(&self) -> Result<Value> {
        use eos_pydantic::value::Dict;
        let zone = self
            .index
            .first()
            .and_then(DateTime::timezone_name)
            .unwrap_or_else(|| "UTC".into());
        let mut types = Dict::new();
        types.insert("date_time".into(), format!("datetime64[us, {zone}]").into());
        for (key, col) in &self.columns {
            if col.len() != self.index.len() {
                return Err(Error::value("column length differs from index"));
            }
            types.insert(
                key.clone().into(),
                Value::from(match col {
                    Column::Floats(_) => "float64",
                    Column::Optional(_) => "object",
                }),
            );
        }
        let mut rows = Dict::new();
        for (i, date) in self.index.iter().enumerate() {
            let stamp = Value::from(date.isoformat('T')?);
            let mut row = Dict::new();
            row.insert("date_time".into(), stamp.clone());
            for (key, col) in &self.columns {
                let value = match col {
                    Column::Floats(v) => v.get(i).copied(),
                    Column::Optional(v) => v.get(i).copied().flatten(),
                };
                row.insert(key.clone().into(), value.map_or(Value::None, Value::Float));
            }
            rows.insert(stamp, Value::Dict(row));
        }
        Ok(Value::Dict(Dict::from_str_pairs(vec![
            ("data".into(), Value::Dict(rows)),
            ("dtypes".into(), Value::Dict(types)),
            ("tz".into(), zone.into()),
            (
                "datetime_columns".into(),
                Value::List(vec!["date_time".into()]),
            ),
        ])))
    }
}

impl OptimizationSolution {
    /// `OptimizationCommonSettings.keys` for this published solution.
    #[must_use]
    pub fn keys(&self) -> Vec<String> {
        let mut keys = vec!["date_time".to_owned()];
        keys.extend(self.solution.columns.iter().map(|(key, _)| key.clone()));
        keys.sort();
        keys.dedup();
        keys
    }
    /// `OptimizationSolution.model_dump(mode="json")`, with the two per-slot frames.
    ///
    /// # Errors
    /// The errors of the frames or their dates.
    pub fn as_json(&self) -> Result<Value> {
        let date = |dt: Option<&DateTime>| -> Result<Value> {
            Ok(match dt {
                None => Value::None,
                Some(d) => Value::from(d.to_iso8601_string()?),
            })
        };
        Ok(Value::Dict(eos_pydantic::value::Dict::from_str_pairs(
            vec![
                ("id".into(), self.id.clone().into()),
                ("generated_at".into(), date(Some(&self.generated_at))?),
                (
                    "comment".into(),
                    self.comment.clone().map_or(Value::None, Value::from),
                ),
                ("valid_from".into(), date(self.valid_from.as_ref())?),
                ("valid_until".into(), date(self.valid_until.as_ref())?),
                (
                    "total_losses_energy_wh".into(),
                    self.total_losses_energy_wh.into(),
                ),
                ("total_revenues_amt".into(), self.total_revenues_amt.into()),
                ("total_costs_amt".into(), self.total_costs_amt.into()),
                (
                    "fitness_score".into(),
                    Value::List(
                        self.fitness_score
                            .iter()
                            .copied()
                            .map(Value::Float)
                            .collect(),
                    ),
                ),
                ("prediction".into(), self.prediction.as_json()?),
                ("solution".into(), self.solution.as_json()?),
            ],
        )))
    }
}

/// A published result keeps all outputs and schedules. The borrowed appliance models
/// are needed only while building a compatibility response before publication.
pub type Published =
    Outcome<crate::task::Task<Vec<eos_appliance::appliancescheduling::ApplianceRun>>>;

impl PlanningOutcome<'_> {
    /// Release references to the run's appliance settings before storing a result.
    pub fn into_published(self) -> Published {
        let Self {
            task,
            plan,
            result,
            breakdown,
            solution,
            optimization_solution,
            energy_management_plan,
            thermal_plans,
        } = self;
        let crate::task::Task {
            problem,
            objective,
            search,
            space,
            grid,
            forecasts,
            battery_ids,
            vehicle_ids,
            inverter_ids,
            appliance_ids,
            appliance_pinned_end_slots,
            thermal,
            appliance_inputs,
            warnings,
        } = task;
        Outcome {
            task: crate::task::Task {
                problem,
                objective,
                search,
                space,
                grid,
                forecasts,
                battery_ids,
                vehicle_ids,
                inverter_ids,
                appliance_ids,
                appliance_pinned_end_slots,
                thermal,
                appliance_inputs: appliance_inputs.into_iter().map(|a| a.runs).collect(),
                warnings,
            },
            plan,
            result,
            breakdown,
            solution,
            optimization_solution,
            energy_management_plan,
            thermal_plans,
        }
    }
}
