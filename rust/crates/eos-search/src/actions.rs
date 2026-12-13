//! Action sets of the single device planning: the control values a device may take per
//! slot.
//!
//! Port of `akkudoktoreos/optimization/search/actions.py`. An action is one row of four
//! numbers `(grid charge level, discharge ceiling, PV charging, export level)` for a
//! battery and `(charge level, 0, 0, 0)` for a vehicle. All of it is plain Python and
//! numpy in the reference, no compiled code.

use eos_kernel::{Plan, PlanningProblem, SimulationResult, simulate};
use eos_models::storage::{StorageParams, levels_with_steps};
use eos_numeric::{NdArray, np, py};
use eos_objective::objective::Objective;

use crate::broadcast;
use crate::error::{Error, tuple_item};
use crate::settings::{SearchSettings, sorted_floats};

/// Column of the grid charge level of an action.
pub const COL_GRID: usize = 0;
/// Column of the discharge ceiling.
pub const COL_DISCHARGE: usize = 1;
/// Column of the PV charge permission.
pub const COL_PV: usize = 2;
/// Column of the export level.
pub const COL_EXPORT: usize = 3;
/// Number of columns of an action.
pub const N_COLUMNS: usize = 4;

/// The actions of one device for every slot.
///
/// Port of the frozen dataclass `actions.py:ActionTable`.
#[derive(Debug, Clone, PartialEq)]
pub struct ActionTable {
    /// `(slots, actions, 4)` control values.
    pub values: NdArray<f64>,
    /// `(slots, actions)` 1 where the action is worth trying in the slot (`uint8`).
    pub valid: NdArray<u8>,
    /// `(slots, actions)` cost of the action that the simulation does not report \[EUR\].
    pub extra: NdArray<f64>,
}

/// Returns the row `index` of an array of two dimensions; for the arrays of a checked plan
/// (see [`Plan::validate`]) and of a simulation.
pub(crate) fn row<T>(array: &NdArray<T>, index: usize) -> &[T] {
    let width = array.shape()[1];
    &array.as_slice()[index * width..(index + 1) * width]
}

/// Returns the row `index` of an array of two dimensions for writing.
pub(crate) fn row_mut<T>(array: &mut NdArray<T>, index: usize) -> &mut [T] {
    let width = array.shape()[1];
    &mut array.as_mut_slice()[index * width..(index + 1) * width]
}

/// Returns `count` levels spread evenly over the levels; the largest one stays.
///
/// Port of `actions.py:thin`. The picks are the set
/// `{max(round((j + 1) * len / count) - 1, 0)}`, sorted; `round` of the int division is
/// Python's, halves to even.
#[must_use]
pub fn thin(levels: &[f64], count: i64) -> Vec<f64> {
    let ordered = sorted_floats(levels);
    let length = i64::try_from(ordered.len()).expect("a length");
    if count >= length {
        return ordered;
    }
    let mut picks: Vec<i64> = (0..count)
        .map(|j| {
            let share = py::true_div_int((j + 1) * length, count).expect("count is positive");
            py::max(py::round(share).expect("a finite share") - 1, 0)
        })
        .collect();
    picks.sort_unstable();
    picks.dedup();
    picks
        .into_iter()
        .map(|index| ordered[usize::try_from(index).expect("a pick in the levels")])
        .collect()
}

/// Returns the positive charge levels of a storage, ascending, each once.
///
/// Port of `actions.py:positive_levels`: `tuple(sorted({float(rate) for rate in rates if
/// rate > 0.0}))`. NaN is not positive, so the set holds none.
#[must_use]
pub fn positive_levels(rates: &[f64]) -> Vec<f64> {
    let mut levels = sorted_floats(
        &rates
            .iter()
            .copied()
            .filter(|&rate| rate > 0.0)
            .collect::<Vec<_>>(),
    );
    levels.dedup_by(|a, b| a == b);
    levels
}

/// Returns the positive charge levels a plan may have, ascending.
///
/// Port of `actions.py:planned_levels`. With a grid import limit these are the charge
/// levels and, between the smallest and the largest of them, the multiples of
/// `charge_power_step_w`.
///
/// # Errors
///
/// What [`levels_with_steps`] returns.
pub fn planned_levels(problem: &PlanningProblem, unit: &StorageParams) -> Result<Vec<f64>, Error> {
    if problem.grid.import_limit_w.is_none() {
        return Ok(positive_levels(&unit.charge_rates));
    }
    Ok(positive_levels(&levels_with_steps(unit)?))
}

/// Returns whether the inverter of the battery can charge it from the grid.
///
/// Port of `actions.py:ac_charge_possible`: the first inverter of the battery decides.
#[must_use]
pub fn ac_charge_possible(problem: &PlanningProblem, battery: usize) -> bool {
    for inverter in &problem.inverters {
        if inverter.battery_index == Some(battery) {
            return inverter.ac_to_dc_efficiency > 0.0
                && inverter
                    .max_ac_charge_power_w
                    .is_none_or(|limit| limit > 0.0);
        }
    }
    false
}

/// Returns whether the battery can be exported to the grid through its inverter.
///
/// Port of `actions.py:export_possible`.
///
/// # Errors
///
/// `IndexError("tuple index out of range")` for a battery the problem does not have.
pub fn export_possible(problem: &PlanningProblem, battery: usize) -> Result<bool, Error> {
    let unit = tuple_item(&problem.batteries, battery)?;
    let limit = problem.grid.export_limit_w;
    Ok(problem.direct_marketing
        && limit.is_none_or(|limit| limit > 0.0)
        && unit.max_discharge_power_w > 0.0
        && unit.capacity_wh > 0.0
        && problem
            .inverters
            .iter()
            .any(|inverter| inverter.battery_index == Some(battery) && inverter.max_power_w > 0.0))
}

/// Returns the number of slots from slot 0 in which a battery holds its full charge.
///
/// Port of `actions.py:held_slots`.
///
/// # Errors
///
/// `IndexError("tuple index out of range")` for a battery the problem does not have.
pub fn held_slots(problem: &PlanningProblem, battery: usize) -> Result<usize, Error> {
    let hold = tuple_item(&problem.batteries, battery)?.full_charge_hold_slots;
    let slots = i64::try_from(problem.slots()).expect("a count");
    Ok(usize::try_from(py::min(py::max(hold, 0), slots)).expect("not negative"))
}

/// Returns the control values of a held full charge.
///
/// Port of `actions.py:held_action`: grid charging at the highest level with PV charging,
/// or PV charging only where the inverter cannot charge from the grid.
///
/// # Errors
///
/// `IndexError("tuple index out of range")` for a battery the problem does not have.
pub fn held_action(problem: &PlanningProblem, battery: usize) -> Result<[f64; 4], Error> {
    let unit = tuple_item(&problem.batteries, battery)?;
    let levels = if ac_charge_possible(problem, battery) {
        positive_levels(&unit.charge_rates)
    } else {
        Vec::new()
    };
    Ok([levels.last().copied().unwrap_or(0.0), 0.0, 1.0, 0.0])
}

/// Returns the part of each slot that is simulated (below 1 only for slot 0).
///
/// Port of `actions.py:slot_scale`.
#[must_use]
pub fn slot_scale(problem: &PlanningProblem) -> Vec<f64> {
    let mut scale = vec![1.0; problem.slots()];
    if let Some(first) = scale.first_mut() {
        *first = problem.first_slot_fraction;
    }
    scale
}

/// Returns per slot the largest level whose grid energy fits the headroom, 0 for none.
///
/// Port of `actions.py:_fill_level`. The arrays have one dimension and are broadcast as
/// numpy does: one of length 1 stands for every slot, also for a float of the reference.
/// The result starts as `np.zeros(len(headroom_wh))`; each level is
/// `np.where(np.minimum(level * energy_per_level_wh, max_energy_wh) <= headroom_wh, level,
/// fill)`.
///
/// # Errors
///
/// numpy's `ValueError` for lengths that do not broadcast, in the order of the reference.
/// With no levels nothing is broadcast.
pub fn fill_level(
    levels: &[f64],
    energy_per_level_wh: &[f64],
    headroom_wh: &[f64],
    max_energy_wh: &[f64],
) -> Result<Vec<f64>, Error> {
    let mut fill = vec![0.0; headroom_wh.len()];
    for &level in levels {
        let energy_wh = broadcast::map1(energy_per_level_wh, max_energy_wh, |energy, max| {
            np::minimum(level * energy, max)
        })?;
        let fits = broadcast::map1(&energy_wh, headroom_wh, |energy, headroom| {
            energy <= headroom
        })?;
        fill = broadcast::where_scalar((&[fits.len()], &fits), level, (&[fill.len()], &fill))?.1;
    }
    Ok(fill)
}

/// Returns the same as [`fill_level`], fast for many ascending levels.
///
/// Port of `actions.py:_fill_step`, with the broadcasting of [`fill_level`].
///
/// # Errors
///
/// numpy's `IndexError` for no levels and at least one slot, its `ValueError` for lengths
/// that do not broadcast, in the order of the reference.
pub fn fill_step(
    levels: &[f64],
    energy_per_level_wh: &[f64],
    headroom_wh: &[f64],
    max_energy_wh: &[f64],
) -> Result<Vec<f64>, Error> {
    let count = levels.len();
    let ratio = broadcast::map1(headroom_wh, energy_per_level_wh, |headroom, energy| {
        headroom / energy
    })?;
    let mut fitting: Vec<usize> = ratio
        .iter()
        .map(|&ratio| np::searchsorted_right(levels, ratio))
        .collect();
    let mut below = Vec::with_capacity(fitting.len());
    for &fits in &fitting {
        // `ordered[np.maximum(fitting - 1, 0)]`
        let Some(&level) = levels.get(fits.saturating_sub(1)) else {
            return Err(Error::numpy_index(0, 0, 0));
        };
        below.push(level);
    }
    // Rounding of the division must not give a level that does not fit. The lengths are
    // those of `ratio`, which broadcasts both operands.
    let energy = broadcast::map1(&below, energy_per_level_wh, |level, energy| level * energy)?;
    let above = broadcast::map1(&energy, headroom_wh, |energy, headroom| energy > headroom)?;
    for (fits, &above) in fitting.iter_mut().zip(&above) {
        if *fits > 0 && above {
            *fits -= 1;
        }
    }
    let unlimited = broadcast::map1(max_energy_wh, headroom_wh, |max, headroom| max <= headroom)?;
    fitting = broadcast::where_scalar(
        (&[unlimited.len()], &unlimited),
        count,
        (&[fitting.len()], &fitting),
    )?
    .1;
    Ok(fitting
        .iter()
        .map(|&fits| if fits == 0 { 0.0 } else { levels[fits - 1] })
        .collect())
}

/// Returns per slot the energy a device can draw within the grid import limit \[Wh\].
///
/// Port of `actions.py:import_headroom`. Grid charging of the batteries that shave peaks
/// is cut for every other device; their grid charge is summed over the batteries with
/// numpy's `sum(axis=0)`. The arrays of the result are read and broadcast as numpy does:
/// the result has one dimension for the arrays of a simulation, more for a grid charge of
/// more than two.
///
/// # Errors
///
/// `ValueError("Import headroom requires a grid import limit.")` without a limit; numpy's
/// `IndexError` of `battery_grid_charge_ac_wh[cut]` and its `ValueError`s for shapes that
/// do not broadcast.
pub fn import_headroom(
    problem: &PlanningProblem,
    baseline: &SimulationResult,
    shaves_peaks: bool,
) -> Result<NdArray<f64>, Error> {
    let Some(limit_w) = problem.grid.import_limit_w else {
        return Err(Error::value(
            "Import headroom requires a grid import limit.",
        ));
    };
    let mut used_wh: Dense<f64> = (
        vec![baseline.grid_import_wh.len()],
        baseline.grid_import_wh.clone(),
    );
    let cut: Vec<usize> = (0..problem.batteries.len())
        .filter(|&index| problem.batteries[index].peak_shaving)
        .collect();
    if !cut.is_empty() && !shaves_peaks {
        let (shape, values) = broadcast::items(&baseline.battery_grid_charge_ac_wh, &cut)?;
        // C order: the axes after the first are summed as one of their product.
        let width: usize = shape[1..].iter().product();
        let rows = NdArray::from_vec(&[cut.len(), width], values).expect("the shape of a copy");
        let summed = np::sum_axis0(&rows);
        used_wh = broadcast::map(
            (&used_wh.0, &used_wh.1),
            (&shape[1..], &summed),
            |used, charge| used - charge,
        )?;
    }
    let rated = limit_w * problem.slot_duration_h;
    let scale: Vec<f64> = slot_scale(problem)
        .iter()
        .map(|&scale| rated * scale)
        .collect();
    let (shape, values) = broadcast::map(
        (&[scale.len()], &scale),
        (&used_wh.0, &used_wh.1),
        |rated, used| rated - used,
    )?;
    Ok(NdArray::from_vec(&shape, values).expect("the broadcast shape"))
}

/// Returns whether two rows of a result are equal in every slot: `np.all(a == b, axis=0)`
/// of the arrays of all devices, per slot.
fn all_equal_per_slot(left: &NdArray<f64>, right: &NdArray<f64>) -> Vec<bool> {
    let [rows, slots] = [left.shape()[0], left.shape()[1]];
    (0..slots)
        .map(|slot| (0..rows).all(|device| left[[device, slot]] == right[[device, slot]]))
        .collect()
}

/// Returns `plan` without grid charging that the import limit cuts to nothing, `None` if
/// nothing changes (the reference returns the plan object itself then).
///
/// Port of `actions.py:drop_cut_charge`. Such a slot is held. It is only changed if its
/// simulation stays the same.
///
/// # Errors
///
/// numpy's `IndexError` of `plan.battery_grid_charge[cut]` (see [`broadcast::items`]),
/// what [`simulate`] and [`held_slots`] return. The plan is checked by the simulation
/// before any other of its rows is read.
pub fn drop_cut_charge(problem: &PlanningProblem, plan: &Plan) -> Result<Option<Plan>, Error> {
    let cut: Vec<usize> = (0..problem.batteries.len())
        .filter(|&index| problem.batteries[index].peak_shaving)
        .collect();
    if problem.grid.import_limit_w.is_none()
        || !broadcast::items(&plan.battery_grid_charge, &cut)?
            .1
            .iter()
            .any(|&level| level != 0.0)
    {
        return Ok(None);
    }
    let mut candidate: Option<Plan> = None;
    let reference = simulate(problem, plan, 0, None, None, None)?;
    for &battery in &cut {
        let current = candidate.as_ref().unwrap_or(plan);
        let level = row(&current.battery_grid_charge, battery).to_vec();
        let charged = row(&reference.battery_grid_charge_ac_wh, battery);
        let mut empty: Vec<bool> = level
            .iter()
            .zip(charged)
            .map(|(&level, &charge)| level > 0.0 && charge == 0.0)
            .collect();
        let hold = held_slots(problem, battery)?;
        for value in empty.iter_mut().take(hold) {
            *value = false; // a held full charge keeps its action
        }
        if !empty.iter().any(|&slot| slot) {
            continue;
        }
        let mut trial = current.copy();
        for (value, &drop) in row_mut(&mut trial.battery_grid_charge, battery)
            .iter_mut()
            .zip(&empty)
        {
            if drop {
                *value = 0.0;
            }
        }
        let result = simulate(problem, &trial, 0, None, None, Some(&reference.soc_wh))?;
        let mut same: Vec<bool> = empty
            .iter()
            .zip(result.grid_import_wh.iter().zip(&reference.grid_import_wh))
            .map(|(&empty, (a, b))| empty && a == b)
            .collect();
        for (after, before) in [
            (&result.charge_raw_wh, &reference.charge_raw_wh),
            (&result.charge_stored_wh, &reference.charge_stored_wh),
            (&result.discharge_raw_wh, &reference.discharge_raw_wh),
        ] {
            for (value, equal) in same.iter_mut().zip(all_equal_per_slot(after, before)) {
                *value &= equal;
            }
        }
        if same.iter().any(|&slot| slot) {
            for ((value, &same), &old) in row_mut(&mut trial.battery_grid_charge, battery)
                .iter_mut()
                .zip(&same)
                .zip(&level)
            {
                *value = if same { 0.0 } else { old };
            }
            candidate = Some(trial);
        }
    }
    Ok(candidate)
}

/// Returns a copy of `plan` in which one device does nothing.
///
/// Port of `actions.py:neutral_plan`. A battery then neither charges from the grid,
/// exports nor discharges.
///
/// # Errors
///
/// numpy's errors of `array[index] = 0.0` (see [`broadcast::item`]) for the vehicle, then
/// for the grid charge, export and discharge rows of the battery, in this order.
pub fn neutral_plan(
    plan: &Plan,
    battery: Option<usize>,
    vehicle: Option<usize>,
) -> Result<Plan, Error> {
    let mut copy = plan.copy();
    if let Some(vehicle) = vehicle {
        broadcast::item_mut(&mut copy.vehicle_charge, vehicle)?
            .1
            .fill(0.0);
    }
    if let Some(battery) = battery {
        for array in [
            &mut copy.battery_grid_charge,
            &mut copy.battery_export,
            &mut copy.battery_discharge_limit,
        ] {
            broadcast::item_mut(array, battery)?.1.fill(0.0);
        }
    }
    Ok(copy)
}

/// An array of numpy: its shape and its elements in C order.
type Dense<T> = (Vec<usize>, Vec<T>);

/// Returns `a & b` of numpy for two boolean arrays.
fn and(a: &Dense<bool>, b: (&[usize], &[bool])) -> Result<Dense<bool>, Error> {
    broadcast::map((&a.0, &a.1), b, |x, y| x & y)
}

/// Returns `a == b` of numpy for two float arrays.
fn equal(a: (&[usize], &[f64]), b: (&[usize], &[f64])) -> Result<Dense<bool>, Error> {
    broadcast::map(a, b, |x, y| x == y)
}

/// Returns an array of numpy as an operand.
fn whole<T>(array: &NdArray<T>) -> (&[usize], &[T]) {
    (array.shape(), array.as_slice())
}

/// Returns a vector as an operand of one dimension.
fn vector(values: &[f64]) -> ([usize; 1], &[f64]) {
    ([values.len()], values)
}

/// Writes `target &= other` of numpy.
fn and_in_place(target: &mut Dense<bool>, other: (&[usize], &[bool])) -> Result<(), Error> {
    broadcast::in_place(&target.0, other.0)?;
    for (value, position) in target.1.iter_mut().zip(broadcast::positions(&target.0)) {
        *value &= other.1[broadcast::offset(&position, other.0)];
    }
    Ok(())
}

/// Writes `array[index] = np.where(condition, value, other)` of numpy.
fn set_where(
    array: &mut NdArray<f64>,
    index: usize,
    condition: &Dense<bool>,
    value: f64,
    other: (&[usize], &[f64]),
) -> Result<(), Error> {
    let chosen = broadcast::where_scalar((&condition.0, &condition.1), value, other)?;
    let (shape, elements) = broadcast::item_mut(array, index)?;
    broadcast::assign((&shape, elements), (&chosen.0, &chosen.1))
}

/// Raises positive discharge ceilings where the largest level delivers the same energy;
/// `None` if nothing changes (the reference returns the plan object itself then).
///
/// Port of `actions.py:normalize_discharge`. One battery at a time is probed from the
/// original state of charge of each slot; the ceilings and the reference simulation are
/// those of the original plan, the trial is a copy of the candidate so far. The rows of
/// the plan are read before a simulation checks the plan, and a given reference is not
/// checked, so they are read and compared as numpy does (see [`broadcast`]).
///
/// # Errors
///
/// What [`simulate`] returns, and numpy's errors of the rows and of their elementwise
/// operations in the order of the reference.
pub fn normalize_discharge(
    problem: &PlanningProblem,
    plan: &Plan,
    settings: &SearchSettings,
    reference: Option<&SimulationResult>,
) -> Result<Option<Plan>, Error> {
    let mut candidate: Option<Plan> = None;
    let mut own_reference: Option<SimulationResult> = None;
    for battery in 0..problem.batteries.len() {
        let levels = settings.discharge_levels_of(battery);
        let Some(&top) = levels.last() else {
            continue;
        };
        let ceiling = broadcast::item(&plan.battery_discharge_limit, battery)?;
        let below: Dense<bool> = (
            ceiling.0.to_vec(),
            ceiling
                .1
                .iter()
                .map(|&ceiling| ceiling > 0.0 && ceiling < top)
                .collect(),
        );
        let export = broadcast::item(&plan.battery_export, battery)?;
        let no_export: Vec<bool> = export.1.iter().map(|&export| export == 0.0).collect();
        let eligible = and(&below, (export.0, &no_export))?;
        if !eligible.1.iter().any(|&slot| slot) {
            continue;
        }
        let reference = match reference {
            Some(reference) => reference,
            None => {
                if own_reference.is_none() {
                    own_reference = Some(simulate(problem, plan, 0, None, None, None)?);
                }
                own_reference.as_ref().expect("simulated")
            }
        };
        let mut trial = candidate.as_ref().unwrap_or(plan).copy();
        broadcast::mask_fill(
            &mut trial.battery_discharge_limit,
            battery,
            (&eligible.0, &eligible.1),
            top,
        )?;
        let result = simulate(problem, &trial, 0, None, None, Some(&reference.soc_wh))?;
        let mut equivalent = eligible;
        for (after, before) in [
            (&result.discharge_raw_wh, &reference.discharge_raw_wh),
            (&result.discharge_dc_wh, &reference.discharge_dc_wh),
            (
                &result.battery_discharge_ac_wh,
                &reference.battery_discharge_ac_wh,
            ),
        ] {
            let same = equal(
                broadcast::item(after, battery)?,
                broadcast::item(before, battery)?,
            )?;
            equivalent = and(&equivalent, (&same.0, &same.1))?;
        }
        if equivalent.1.iter().any(|&slot| slot) {
            set_where(
                &mut trial.battery_discharge_limit,
                battery,
                &equivalent,
                top,
                ceiling,
            )?;
            candidate = Some(trial);
        }
    }
    Ok(candidate)
}

/// Allows discharging where the plan only holds a battery at its reserve; `None` if
/// nothing changes (the reference returns the plan object itself then).
///
/// Port of `actions.py:release_reserve`. A held slot (no grid charging, no export, no
/// discharging) where a floor above the minimum state of charge applies gets the largest
/// discharge ceiling with PV charging on, if its simulation stays the same. The rows of
/// the plan and a given reference are read and compared as numpy does, see
/// [`normalize_discharge`].
///
/// # Errors
///
/// What [`simulate`] and [`PlanningProblem::kernel_arrays`] return, and numpy's errors of
/// the rows and of their elementwise operations in the order of the reference.
pub fn release_reserve(
    problem: &PlanningProblem,
    plan: &Plan,
    settings: &SearchSettings,
    reference: Option<&SimulationResult>,
) -> Result<Option<Plan>, Error> {
    let floors = &problem.kernel_arrays()?.storage_floor;
    let mut candidate: Option<Plan> = None;
    let mut own_reference: Option<SimulationResult> = None;
    for (battery, unit) in problem.batteries.iter().enumerate() {
        let levels = settings.discharge_levels_of(battery);
        let Some(&top) = levels.last() else {
            continue;
        };
        if unit.max_discharge_power_w <= 0.0 || unit.capacity_wh <= 0.0 {
            continue;
        }
        let min_soc_wh = unit.min_soc_pct / 100.0 * unit.capacity_wh;
        let floor = broadcast::item(floors, battery)?;
        let mut held: Dense<bool> = (
            floor.0.to_vec(),
            floor.1.iter().map(|&floor| floor > min_soc_wh).collect(),
        );
        for array in [
            &plan.battery_discharge_limit,
            &plan.battery_grid_charge,
            &plan.battery_export,
        ] {
            let (shape, values) = broadcast::item(array, battery)?;
            let zero: Vec<bool> = values.iter().map(|&value| value == 0.0).collect();
            held = and(&held, (shape, &zero))?;
        }
        if !held.1.iter().any(|&slot| slot) {
            continue;
        }
        let reference = match reference {
            Some(reference) => reference,
            None => {
                if own_reference.is_none() {
                    own_reference = Some(simulate(problem, plan, 0, None, None, None)?);
                }
                own_reference.as_ref().expect("simulated")
            }
        };
        let current = candidate.as_ref().unwrap_or(plan);
        let mut trial = current.copy();
        let mask = (held.0.as_slice(), held.1.as_slice());
        broadcast::mask_fill(&mut trial.battery_discharge_limit, battery, mask, top)?;
        broadcast::mask_fill(&mut trial.battery_pv_charge, battery, mask, 1.0)?;
        let result = simulate(problem, &trial, 0, None, None, Some(&reference.soc_wh))?;
        let mut same = held.clone();
        for (after, before) in [
            (&result.charge_raw_wh, &reference.charge_raw_wh),
            (&result.discharge_raw_wh, &reference.discharge_raw_wh),
            (&result.discharge_dc_wh, &reference.discharge_dc_wh),
            (
                &result.battery_discharge_ac_wh,
                &reference.battery_discharge_ac_wh,
            ),
            (
                &result.battery_grid_charge_ac_wh,
                &reference.battery_grid_charge_ac_wh,
            ),
        ] {
            let equal = equal(whole(after), whole(before))?;
            let all = broadcast::all_axis0((&equal.0, &equal.1));
            and_in_place(&mut same, (&all.0, &all.1))?;
        }
        let (import_shape, import) = vector(&result.grid_import_wh);
        let (import_before, import_reference) = vector(&reference.grid_import_wh);
        let imports = equal((&import_shape, import), (&import_before, import_reference))?;
        let (export_shape, export) = vector(&result.grid_export_wh);
        let (export_before, export_reference) = vector(&reference.grid_export_wh);
        let exports = equal((&export_shape, export), (&export_before, export_reference))?;
        let grid = and(&imports, (&exports.0, &exports.1))?;
        and_in_place(&mut same, (&grid.0, &grid.1))?;
        if same.1.iter().any(|&slot| slot) {
            let mut released = current.copy();
            set_where(
                &mut released.battery_discharge_limit,
                battery,
                &same,
                top,
                broadcast::item(&current.battery_discharge_limit, battery)?,
            )?;
            set_where(
                &mut released.battery_pv_charge,
                battery,
                &same,
                1.0,
                broadcast::item(&current.battery_pv_charge, battery)?,
            )?;
            candidate = Some(released);
        }
    }
    Ok(candidate)
}

/// One row of the action table being built, with the index of its discharge level and
/// whether it exports.
struct Rows {
    rows: Vec<[f64; 4]>,
    discharge_rank: Vec<Option<usize>>,
    export_row: Vec<bool>,
}

impl Rows {
    fn add(&mut self, row: [f64; 4], rank: Option<usize>, export: bool) {
        self.rows.push(row);
        self.discharge_rank.push(rank);
        self.export_row.push(export);
    }
}

/// Returns `a * b` of a float and an array, per slot.
fn scaled(factor: f64, values: &[f64]) -> Vec<f64> {
    values.iter().map(|&value| factor * value).collect()
}

/// Returns `np.isin(value, levels)` of one value.
fn listed(value: f64, levels: &[f64]) -> bool {
    levels.contains(&value)
}

/// Builds the action table of a battery against the current plan of the other devices.
///
/// Port of `actions.py:battery_actions`.
///
/// - `levels_count`: thin each list of levels to this many entries (pair moves); `None`
///   keeps all.
///
/// # Errors
///
/// What [`simulate`], [`Objective::break_even_cost_per_level`], [`planned_levels`] and
/// [`import_headroom`] return; `IndexError` for a battery the problem does not have.
///
/// # Panics
///
/// For a battery without inverter, where the reference raises `StopIteration`: a valid
/// problem gives every battery one.
pub fn battery_actions(
    problem: &PlanningProblem,
    objective: &Objective<'_>,
    settings: &SearchSettings,
    plan: &Plan,
    battery: usize,
    levels_count: Option<i64>,
) -> Result<ActionTable, Error> {
    let slots = problem.slots();
    let unit = tuple_item(&problem.batteries, battery)?;
    let scale = slot_scale(problem);
    let slot_h = problem.slot_duration_h;
    let inverter = problem
        .inverters
        .iter()
        .find(|inverter| inverter.battery_index == Some(battery))
        .expect("every battery of a valid problem has an inverter");

    let mut grid_levels = if ac_charge_possible(problem, battery) {
        positive_levels(&unit.charge_rates)
    } else {
        Vec::new()
    };
    let can_discharge = unit.max_discharge_power_w > 0.0 && unit.capacity_wh > 0.0;
    let mut discharge_levels = if can_discharge {
        settings.discharge_levels_of(battery)
    } else {
        Vec::new()
    };
    let mut export_levels = if export_possible(problem, battery)? {
        settings.export_levels_of(battery)
    } else {
        Vec::new()
    };
    let all_grid_levels = grid_levels.clone();
    if let Some(count) = levels_count {
        grid_levels = thin(&grid_levels, count);
        discharge_levels = thin(&discharge_levels, count);
        export_levels = thin(&export_levels, count);
    }
    let pv_switchable = settings.pv_switchable_of(battery);

    let mut table = Rows {
        rows: Vec::new(),
        discharge_rank: Vec::new(),
        export_row: Vec::new(),
    };
    if pv_switchable {
        table.add([0.0, 0.0, 0.0, 0.0], None, false);
    }
    table.add([0.0, 0.0, 1.0, 0.0], None, false);
    for &level in &grid_levels {
        table.add([level, 0.0, 1.0, 0.0], None, false);
    }
    for (rank, &level) in discharge_levels.iter().enumerate() {
        table.add([0.0, level, 1.0, 0.0], Some(rank), false);
    }
    for &level in &export_levels {
        table.add([0.0, 1.0, 0.0, level], None, true);
    }

    let count = table.rows.len() + 1; // the last column is "fill the grid limit"
    let mut values = NdArray::try_filled(&[slots, count, N_COLUMNS], 0.0)?;
    for slot in 0..slots {
        for (index, action) in table.rows.iter().enumerate() {
            for (column, &value) in action.iter().enumerate() {
                values[[slot, index, column]] = value;
            }
        }
    }
    let mut valid: NdArray<u8> = NdArray::try_filled(&[slots, count], 1)?;
    let mut extra = NdArray::try_filled(&[slots, count], 0.0)?;
    let cost_per_level = objective.break_even_cost_per_level(battery)?;
    for (index, action) in table.rows.iter().enumerate() {
        for slot in 0..slots {
            extra[[slot, index]] = action[COL_GRID] * cost_per_level[slot];
        }
    }

    // For a single battery with constant discharge efficiency, prune ceilings that can
    // always supply the request.
    if !discharge_levels.is_empty()
        && problem.batteries.len() == 1
        && levels_count.is_none()
        && unit.discharging_efficiency_curve.is_none()
    {
        let neutral = neutral_plan(plan, Some(battery), None)?;
        let baseline = simulate(problem, &neutral, 0, None, None, None)?;
        let need_wh: Vec<f64> = (0..slots)
            .map(|slot| {
                baseline.grid_import_wh[slot] + baseline.battery_discharge_ac_wh[[battery, slot]]
            })
            .collect();
        // min((efficiency for _, efficiency in curve or ()), default=...): Python's min,
        // the first of equal values, a NaN first stays.
        let efficiency = match &inverter.dc_to_ac_efficiency_curve {
            Some(curve) if !curve.is_empty() => curve
                .iter()
                .skip(1)
                .fold(curve[0].1, |lowest, &(_, efficiency)| {
                    py::min(lowest, efficiency)
                }),
            _ => inverter.dc_to_ac_efficiency,
        };
        let rated = unit.max_discharge_power_w * slot_h;
        let conversion = unit.discharging_efficiency * efficiency;
        let guaranteed_ac_wh: Vec<f64> = scale.iter().map(|&s| rated * s * conversion).collect();
        let top_rank = discharge_levels.len() - 1;
        for (index, rank) in table.discharge_rank.iter().enumerate() {
            if let Some(rank) = *rank {
                for slot in 0..slots {
                    let limiting = discharge_levels[rank] * guaranteed_ac_wh[slot] <= need_wh[slot];
                    valid[[slot, index]] =
                        u8::from(need_wh[slot] > 0.0 && (limiting || rank == top_rank));
                }
            }
        }
    }
    for (index, &is_export) in table.export_row.iter().enumerate() {
        if is_export {
            for slot in 0..slots {
                valid[[slot, index]] = u8::from(problem.feed_in_tariff_per_wh[slot] > 0.0);
            }
        }
    }

    let fill = count - 1;
    for slot in 0..slots {
        valid[[slot, fill]] = 0;
    }
    if !grid_levels.is_empty() && problem.grid.import_limit_w.is_some() {
        let neutral = neutral_plan(plan, Some(battery), None)?;
        let baseline = simulate(problem, &neutral, 0, None, None, None)?;
        let headroom = import_headroom(problem, &baseline, unit.peak_shaving)?;
        let headroom = headroom.as_slice();
        let rated = unit.max_charge_power_w * slot_h;
        let divisor = py::max(inverter.ac_to_dc_efficiency, 1e-9);
        let per_level: Vec<f64> = scale.iter().map(|&s| rated * s / divisor).collect();
        let max_energy: Vec<f64> = match inverter.max_ac_charge_power_w {
            None => vec![f64::INFINITY; slots],
            Some(limit_w) => {
                let rated = limit_w * slot_h;
                scale.iter().map(|&s| rated * s).collect()
            }
        };
        let level_fill = if unit.charge_power_step_w.is_none() {
            fill_level(&all_grid_levels, &per_level, headroom, &max_energy)?
        } else {
            // The fine levels leave no reserve: convert the headroom as the simulation
            // does.
            let ac_to_dc: Vec<f64> = match &inverter.ac_to_dc_efficiency_curve {
                Some(curve) if !curve.is_empty() => {
                    let points: Vec<f64> = curve.iter().map(|&(point, _)| point).collect();
                    let efficiencies: Vec<f64> = curve.iter().map(|&(_, eff)| eff).collect();
                    let rated = inverter.max_power_w * slot_h;
                    let load: Vec<f64> = scale
                        .iter()
                        .zip(headroom)
                        .map(|(&s, &headroom)| {
                            let rated_wh = rated * s;
                            if rated_wh > 0.0 {
                                headroom / rated_wh
                            } else {
                                1.0
                            }
                        })
                        .collect();
                    np::interp_array(&load, &points, &efficiencies)
                        .map_err(|error| Error::value(error.to_string()))?
                }
                _ => vec![inverter.ac_to_dc_efficiency; slots],
            };
            let converted: Vec<f64> = headroom
                .iter()
                .zip(&ac_to_dc)
                .map(|(&headroom, &factor)| headroom * factor)
                .collect();
            let limit: Vec<f64> = max_energy
                .iter()
                .map(|&energy| energy * inverter.ac_to_dc_efficiency)
                .collect();
            fill_step(
                &planned_levels(problem, unit)?,
                &scaled(unit.max_charge_power_w * slot_h, &scale),
                &converted,
                &limit,
            )?
        };
        for slot in 0..slots {
            let level = level_fill[slot];
            values[[slot, fill, COL_GRID]] = level;
            values[[slot, fill, COL_PV]] = 1.0;
            extra[[slot, fill]] = level * cost_per_level[slot];
            valid[[slot, fill]] = u8::from(level > 0.0 && !listed(level, &grid_levels));
        }
    }
    let hold = held_slots(problem, battery)?;
    if hold > 0 {
        // A held full charge leaves only its own action (one of the rows, never the fill).
        let wanted = held_action(problem, battery)?;
        for slot in 0..hold {
            for index in 0..count - 1 {
                let same = (0..N_COLUMNS)
                    .all(|column| (values[[slot, index, column]] - wanted[column]).abs() <= 1e-12);
                valid[[slot, index]] = u8::from(same);
            }
            valid[[slot, fill]] = 0;
        }
    }
    Ok(ActionTable {
        values,
        valid,
        extra,
    })
}

/// Builds the action table of a vehicle: its charge levels while it is plugged in.
///
/// Port of `actions.py:vehicle_actions`.
///
/// # Errors
///
/// What [`simulate`], [`planned_levels`], [`import_headroom`] and
/// [`PlanningProblem::kernel_arrays`] return; `IndexError` for a vehicle the problem does
/// not have.
pub fn vehicle_actions(
    problem: &PlanningProblem,
    plan: &Plan,
    vehicle: usize,
    levels_count: Option<i64>,
) -> Result<ActionTable, Error> {
    let slots = problem.slots();
    let unit = tuple_item(&problem.vehicles, vehicle)?;
    let scale = slot_scale(problem);
    let slot_h = problem.slot_duration_h;
    let all_levels = positive_levels(&unit.charge_rates);
    let levels = match levels_count {
        None => all_levels.clone(),
        Some(count) => thin(&all_levels, count),
    };
    let count = 1 + levels.len() + 1;
    let mut values = NdArray::try_filled(&[slots, count, N_COLUMNS], 0.0)?;
    let mut valid: NdArray<u8> = NdArray::try_filled(&[slots, count], 0)?;
    for slot in 0..slots {
        valid[[slot, 0]] = 1;
    }
    let storage = problem.batteries.len() + vehicle;
    let availability = &problem.kernel_arrays()?.storage_available;
    let available: Vec<bool> = (0..slots)
        .map(|slot| availability[[storage, slot]] > 0.0)
        .collect();
    for (index, &level) in levels.iter().enumerate() {
        for slot in 0..slots {
            values[[slot, 1 + index, COL_GRID]] = level;
            valid[[slot, 1 + index]] = u8::from(available[slot]);
        }
    }
    let fill = count - 1;
    if !levels.is_empty() && problem.grid.import_limit_w.is_some() {
        let neutral = neutral_plan(plan, None, Some(vehicle))?;
        let baseline = simulate(problem, &neutral, 0, None, None, None)?;
        let headroom = import_headroom(problem, &baseline, false)?;
        let headroom = headroom.as_slice();
        let per_level = scaled(unit.max_charge_power_w * slot_h, &scale);
        let unlimited = vec![f64::INFINITY; slots];
        let level_fill = if unit.charge_power_step_w.is_none() {
            fill_level(&all_levels, &per_level, headroom, &unlimited)?
        } else {
            fill_step(
                &planned_levels(problem, unit)?,
                &per_level,
                headroom,
                &unlimited,
            )?
        };
        for slot in 0..slots {
            let level = level_fill[slot];
            values[[slot, fill, COL_GRID]] = level;
            valid[[slot, fill]] =
                u8::from(level > 0.0 && available[slot] && !listed(level, &levels));
        }
    }
    let extra = NdArray::try_filled(&[slots, count], 0.0)?;
    Ok(ActionTable {
        values,
        valid,
        extra,
    })
}
