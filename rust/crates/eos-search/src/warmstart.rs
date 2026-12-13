//! Start plans: empty, the previous plan moved forward in time, and the rule starts.
//!
//! Port of `search/warmstart.py`.
//!
//! The matrix products of the heat seed are numpy's `@` (the `matmul` ufunc), which calls
//! OpenBLAS: a matrix of the states times a vector is `dgemv('T')` on the C ordered
//! memory, the same kernel as `np.dot` ([`matrix_dot_vector`]), also for the column of an
//! array with a row stride (OpenBLAS copies a strided `x` before the kernel); a matrix
//! times several columns is `dgemm` on the transposed matrices. The device has 2 or 3
//! states, so no product reaches the special cases of a vector of one element.
//! `np.einsum("ij,j->i", ...)` sums each row in two running sums, unfused, see
//! [`einsum_row`].

use eos_kernel::{Plan, PlanningProblem, simulate};
use eos_models::thermal::{RUN_TOLERANCE_W, ThermalParams, fit_electric_limit};
use eos_numeric::{NdArray, np, py};
use eos_objective::objective::{
    N_VALUE_COLUMNS, Objective, VS_EUR_PER_WH, VS_LOWER_WH, VS_UPPER_WH, held_full_charge_soc,
};
use eos_random::default_rng;
use eos_scipy::openblas::{dgemm, matrix_dot_vector};

use crate::actions::{ac_charge_possible, positive_levels};
use crate::broadcast;
use crate::checks::repair_plan;
use crate::error::Error;
use crate::settings::{SearchSettings, SearchSpace, sorted_floats};

/// Two days at the shortest supported interval. The rolling windows bound the seed's work
/// and scratch space as the control horizon grows.
pub const HEAT_SEED_WINDOW_SLOTS: usize = 192;

/// Returns the bounds `start..stop` of the numpy slice `[start:stop]` of an axis of
/// `size` (negative bounds from the end, both cut to the axis).
fn slice_bounds(start: i128, stop: i128, size: usize) -> (usize, usize) {
    let size_signed = size as i128;
    let cut = |bound: i128| {
        let bound = if bound < 0 {
            bound + size_signed
        } else {
            bound
        };
        bound.clamp(0, size_signed) as usize
    };
    let (start, stop) = (cut(start), cut(stop));
    (start, stop.max(start))
}

/// Returns the plan without any decision: batteries discharge and charge from PV, nothing
/// else; each appliance cycle starts in the earliest allowed slot.
///
/// # Errors
///
/// Those of [`Plan::idle`] and [`repair_plan`].
pub fn empty_plan(
    problem: &PlanningProblem,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
) -> Result<Plan, Error> {
    repair_plan(problem, &Plan::idle(problem)?, space, settings)
}

/// Copies `source[:, shift : shift + keep]` into `target[:, :keep]` (`target` of two
/// dimensions) where both have the same number of rows, as numpy reads and assigns: the
/// source has any number of dimensions, and is broadcast to the target.
///
/// # Errors
///
/// `IndexError` for a source of no dimensions ("tuple index out of range" of its shape) or
/// of one ("too many indices"), numpy's `ValueError` for a source that does not broadcast.
fn shift_rows<T: Copy + Default>(
    target: &mut NdArray<T>,
    source: &NdArray<T>,
    shift: usize,
    keep: usize,
) -> Result<(), Error> {
    let (rows, width) = (target.shape()[0], target.shape()[1]);
    let Some(&source_rows) = source.shape().first() else {
        return Err(Error::tuple_index());
    };
    if rows != source_rows {
        return Ok(());
    }
    let rank = source.shape().len();
    if rank < 2 {
        return Err(broadcast::too_many_indices(rank, 2));
    }
    let source_width = source.shape()[1];
    let rest = &source.shape()[2..];
    let part: usize = if rest.contains(&0) {
        0
    } else {
        rest.iter().product()
    };
    let (start, stop) = slice_bounds(shift as i128, shift as i128 + keep as i128, source_width);
    let mut shape = vec![rows, stop - start];
    shape.extend_from_slice(rest);
    let mut values = Vec::with_capacity(rows * (stop - start) * part);
    for row in 0..rows {
        let begin = (row * source_width + start) * part;
        values.extend_from_slice(&source.as_slice()[begin..begin + (stop - start) * part]);
    }
    let mut window = vec![T::default(); rows * keep];
    broadcast::assign((&[rows, keep], &mut window), (&shape, &values))?;
    for row in 0..rows {
        target.as_mut_slice()[row * width..row * width + keep]
            .copy_from_slice(&window[row * keep..(row + 1) * keep]);
    }
    Ok(())
}

/// Returns the starts of an appliance of the previous plan that remain after `shift`:
/// `[int(s) - shift for s in previous.appliance_starts[appliance] if s >= shift]`.
///
/// # Errors
///
/// What [`broadcast::item`] returns; for a row of no dimensions Python's `TypeError` of
/// iterating a numpy int; for a row of more than one, the elements are arrays: numpy's
/// `ValueError` for the truth value of one without exactly one element, and Python's
/// `TypeError` of `int` for one that is kept.
fn remaining_starts(
    starts: &NdArray<i64>,
    appliance: usize,
    shift: usize,
) -> Result<Vec<i64>, Error> {
    let (shape, row) = broadcast::item(starts, appliance)?;
    // A shift is below 2^63.
    let shift = i64::try_from(shift).expect("a shift of 63 bits");
    match shape.len() {
        0 => Err(Error::Type(
            "'numpy.int64' object is not iterable".to_owned(),
        )),
        1 => Ok(row
            .iter()
            .filter(|&&start| start >= shift)
            .map(|&start| start - shift)
            .collect()),
        _ => {
            let part = &shape[1..];
            let size: usize = if part.contains(&0) {
                0
            } else {
                part.iter().product()
            };
            if shape[0] == 0 {
                return Ok(Vec::new());
            }
            match size {
                0 => Err(Error::value(
                    "The truth value of an empty array is ambiguous. Use `array.size > 0` to \
                     check that an array is not empty.",
                )),
                // The first start that is kept is converted with `int`.
                1 if row.iter().any(|&start| start >= shift) => Err(Error::Type(
                    "only 0-dimensional arrays can be converted to Python scalars".to_owned(),
                )),
                1 => Ok(Vec::new()),
                _ => Err(Error::value(
                    "The truth value of an array with more than one element is ambiguous. Use \
                     a.any() or a.all()",
                )),
            }
        }
    }
}

/// Moves a previous plan `shift` slots into the past and fills the end.
///
/// Slot `shift` of the previous plan becomes slot 0; slots after its end take the values
/// of the empty plan. Appliance cycles that had started before `shift` are over; the
/// others keep their start, moved by `shift` and then repaired onto the allowed slots of
/// the new problem.
///
/// # Errors
///
/// `ValueError` for a negative shift; the errors of numpy and Python for arrays of the
/// previous plan of other shapes, in the order of the reference (the arrays are read as
/// numpy reads them, see `shift_rows`); those of [`Plan::idle`] and [`repair_plan`].
pub fn shift_plan(
    problem: &PlanningProblem,
    previous: &Plan,
    shift: i64,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
) -> Result<Plan, Error> {
    let Ok(shift) = usize::try_from(shift) else {
        return Err(Error::value("shift must not be negative."));
    };
    let mut plan = Plan::idle(problem)?;
    let slots = problem.slots();
    let mut previous_slots = 0;
    for array in [
        &previous.battery_grid_charge,
        &previous.vehicle_charge,
        &previous.thermal_heat_w,
    ] {
        if !array.is_empty() {
            // `shape[1]` of a Python tuple
            let width = *array.shape().get(1).ok_or_else(Error::tuple_index)?;
            previous_slots = previous_slots.max(width);
        }
    }
    let keep = py::max(
        py::min(slots as i64, previous_slots as i64 - shift as i64),
        0,
    ) as usize;
    if keep > 0 {
        shift_rows(
            &mut plan.battery_grid_charge,
            &previous.battery_grid_charge,
            shift,
            keep,
        )?;
        shift_rows(
            &mut plan.battery_discharge_limit,
            &previous.battery_discharge_limit,
            shift,
            keep,
        )?;
        shift_rows(
            &mut plan.battery_pv_charge,
            &previous.battery_pv_charge,
            shift,
            keep,
        )?;
        shift_rows(
            &mut plan.battery_export,
            &previous.battery_export,
            shift,
            keep,
        )?;
        shift_rows(
            &mut plan.vehicle_charge,
            &previous.vehicle_charge,
            shift,
            keep,
        )?;
        shift_rows(
            &mut plan.thermal_heat_w,
            &previous.thermal_heat_w,
            shift,
            keep,
        )?;
    }
    let (appliances, cycles) = (
        plan.appliance_starts.shape()[0],
        plan.appliance_starts.shape()[1],
    );
    let previous_appliances = *previous
        .appliance_starts
        .shape()
        .first()
        .ok_or_else(Error::tuple_index)?;
    for appliance in 0..appliances.min(previous_appliances) {
        let remaining = remaining_starts(&previous.appliance_starts, appliance, shift)?;
        for (cycle, start) in remaining.into_iter().take(cycles).enumerate() {
            plan.appliance_starts.as_mut_slice()[appliance * cycles + cycle] = start;
        }
    }
    repair_plan(problem, &plan, space, settings)
}

/// Returns the empty plan with every vehicle charging in its cheapest slots, or `None`.
///
/// A vehicle with a charge target takes its highest charge level in the slots with the
/// lowest import price (while plugged in and before the deadline) until the target energy
/// is covered; a vehicle with active value steps then also takes the cheapest slots left in
/// which the energy costs less than it is worth. `None` if no vehicle charges in the plan.
///
/// The generator is `np.random.default_rng(seed)`; a vehicle draws `slots` normals only if
/// it has a target or value, a charge level, and `noise` is not 0 (NaN draws as well).
///
/// # Errors
///
/// `ValueError` where no charge level covers the rest of the need (`min()` of an empty
/// sequence), and those of the objective, [`empty_plan`] and [`repair_plan`].
pub fn vehicle_rule_plan(
    problem: &PlanningProblem,
    objective: &Objective<'_>,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
    noise: f64,
    seed: u64,
) -> Result<Option<Plan>, Error> {
    let mut plan = empty_plan(problem, space, settings)?;
    let batteries = problem.batteries.len();
    let available = &problem.kernel_arrays()?.storage_available;
    let price = &problem.import_price_per_wh;
    let mut any_rule = false;
    let mut rng = default_rng(u128::from(seed));
    let slots_total = plan.vehicle_charge.shape()[1];
    for (index, unit) in problem.vehicles.iter().enumerate() {
        let wanted = objective.vehicle_target(index)?;
        let values = objective.vehicle_value(index)?;
        let segments = values.shape()[0];
        let rates = sorted_floats(
            &unit
                .charge_rates
                .iter()
                .copied()
                .filter(|&rate| rate > 0.0)
                .collect::<Vec<_>>(),
        );
        if (wanted.is_none() && segments == 0) || rates.is_empty() {
            continue;
        }
        let target_pct = wanted.map_or(unit.initial_soc_pct, |(pct, _)| pct);
        let deadline = objective.vehicle_deadline(index)?;
        let mut need_wh =
            py::max(target_pct - unit.initial_soc_pct, 0.0) / 100.0 * unit.capacity_wh;
        let width = available.shape()[1];
        let row =
            &available.as_slice()[(batteries + index) * width..(batteries + index + 1) * width];
        let slots: Vec<usize> = (0..width)
            .filter(|&slot| row[slot] > 0.0)
            .filter(|&slot| deadline.is_none_or(|deadline| slot as i128 <= deadline))
            .collect();
        let top = rates[rates.len() - 1];
        let order_price: Vec<f64> = if noise == 0.0 {
            price.clone()
        } else {
            let normals = rng.standard_normal(price.len());
            price
                .iter()
                .zip(&normals)
                .map(|(&price, &normal)| price * (1.0 + noise * normal))
                .collect()
        };
        let per_slot_wh =
            top * unit.max_charge_power_w * problem.slot_duration_h * unit.charging_efficiency;
        if (need_wh <= 0.0 && segments == 0) || per_slot_wh <= 0.0 || slots.is_empty() {
            continue;
        }
        let ordered: Vec<f64> = slots.iter().map(|&slot| order_price[slot]).collect();
        let cheapest: Vec<usize> = np::argsort_stable(&ordered)
            .into_iter()
            .map(|position| slots[position])
            .collect();
        let charge = |plan: &mut Plan, slot: usize, level: f64| {
            plan.vehicle_charge.as_mut_slice()[index * slots_total + slot] = level;
        };
        for &slot in &cheapest {
            if need_wh <= 0.0 {
                break;
            }
            let level = if need_wh >= per_slot_wh {
                top
            } else {
                rates
                    .iter()
                    .copied()
                    .filter(|&rate| rate * per_slot_wh / top >= need_wh)
                    .reduce(py::min)
                    .ok_or_else(|| Error::value("min() iterable argument is empty"))?
            };
            charge(&mut plan, slot, level);
            need_wh -= level * per_slot_wh / top;
            any_rule = true;
        }
        if segments == 0 || need_wh > 0.0 {
            continue;
        }
        let stored_wh = unit.initial_soc_pct / 100.0 * unit.capacity_wh;
        let mut stored_wh = py::max(stored_wh, target_pct / 100.0 * unit.capacity_wh) - need_wh;
        let rows: Vec<&[f64]> = values.as_slice().chunks(N_VALUE_COLUMNS).collect();
        for &slot in &cheapest {
            if plan.vehicle_charge.as_slice()[index * slots_total + slot] > 0.0
                || deadline.is_some_and(|deadline| slot as i128 >= deadline)
            {
                continue;
            }
            let ahead: Vec<&[f64]> = rows
                .iter()
                .copied()
                .filter(|row| row[VS_UPPER_WH] > stored_wh)
                .collect();
            let (Some(first), Some(last)) = (ahead.first(), ahead.last()) else {
                break;
            };
            if first[VS_LOWER_WH] > stored_wh + 1e-6
                || order_price[slot] / unit.charging_efficiency >= first[VS_EUR_PER_WH]
            {
                break;
            }
            let room_wh = last[VS_UPPER_WH] - stored_wh;
            let fitting: Vec<f64> = rates
                .iter()
                .copied()
                .filter(|&rate| rate * per_slot_wh / top <= room_wh)
                .collect();
            let level = fitting.last().copied().unwrap_or(rates[0]);
            charge(&mut plan, slot, level);
            stored_wh += level * per_slot_wh / top;
            any_rule = true;
        }
    }
    if any_rule {
        return Ok(Some(repair_plan(problem, &plan, space, settings)?));
    }
    Ok(None)
}

/// Returns `np.einsum("ij,j->i", ...)` of one row: numpy 2.4's
/// `sum_of_products_contig_contig_outstride0_two` in the baseline of its x86-64 build
/// (SSE, two lanes, no FMA): two running sums, blocks of eight products added from the
/// last pair to the first, the rest pair by pair (the missing element of an odd rest
/// adds `0 * 0`), then `lane 0 + lane 1` added to the zero of the output.
#[must_use]
pub fn einsum_row(row: &[f64], vector: &[f64]) -> f64 {
    let mut lanes = [0.0_f64; 2];
    let count = row.len().min(vector.len());
    let mut index = 0;
    while count - index >= 8 {
        for pair in (0..4).rev() {
            for (lane, sum) in lanes.iter_mut().enumerate() {
                let at = index + pair * 2 + lane;
                *sum += row[at] * vector[at];
            }
        }
        index += 8;
    }
    while index < count {
        for (lane, sum) in lanes.iter_mut().enumerate() {
            let at = index + lane;
            let (x, y) = if at < count {
                (row[at], vector[at])
            } else {
                (0.0, 0.0)
            };
            *sum += x * y;
        }
        index += 2;
    }
    0.0 + (lanes[0] + lanes[1])
}

/// Returns `dynamics_a[slot] @ vector` for a device of two or three states.
fn times_dynamics(unit: &ThermalParams, slot: usize, vector: &[f64]) -> Vec<f64> {
    let states = unit.states();
    let block = states * states;
    let matrix = &unit.dynamics_a().as_slice()[slot * block..(slot + 1) * block];
    matrix_dot_vector(matrix, states, states, vector)
}

/// Returns heat for an unheated room when time ran out before scheduling the source \[W\].
///
/// Finds the warmest reachable trajectory with the allowed heat of each slot,
/// conservatively budgeting a fresh compressor start wherever it may run, then reduces its
/// heat early to late while retaining enough to meet the future comfort and protection
/// minima as far as reachable, in overlapping windows of [`HEAT_SEED_WINDOW_SLOTS`].
///
/// The room and the budget are read as numpy reads them: the room is compared with the
/// targets (one value stands for every slot), then sliced per window; the budget of a slot
/// is read where the heat pump may run in it.
///
/// # Errors
///
/// numpy's `ValueError` for a room whose length does not broadcast to the slots, its
/// `IndexError` for a budget without the slot and those of [`fit_electric_limit`] and
/// [`trim_heat_window`]. A device that never heats, or a room at its targets, returns no
/// heat before the budget is read.
pub fn thermal_rule_heat(
    unit: &ThermalParams,
    unheated_room_c: &[f64],
    electric_budget_wh: &[f64],
) -> Result<Vec<f64>, Error> {
    let slots = unit.slots();
    let band = |slot: usize| py::min(slot + 1, slots - 1);
    let comfort = unit.comfort_min_c();
    let protection = unit.protection_min_c();
    // Leave room for rounding in the full simulation, which compares the floor directly.
    let target: Vec<f64> = (0..slots)
        .map(|slot| np::maximum(comfort[band(slot)], protection[band(slot)] + 1e-6))
        .collect();
    let mut heat = vec![0.0; slots];
    let mut top = unit.heat_limit_w();
    if !top.iter().any(|&value| value != 0.0) {
        return Ok(heat);
    }
    let below = broadcast::map1(unheated_room_c, &target, |room, target| room < target)?;
    if !below.iter().any(|&below| below) {
        return Ok(heat);
    }
    for (slot, limit) in top.iter_mut().enumerate() {
        if *limit > RUN_TOLERANCE_W {
            // Read in the condition or as the argument of the call.
            let budget = *electric_budget_wh
                .get(slot)
                .ok_or_else(|| Error::numpy_position(slot, 0, electric_budget_wh.len()))?;
            if unit.max_electric_power_w().is_finite() || budget.is_finite() {
                let previous = if slot == 0 && unit.initial_running() {
                    1.0
                } else {
                    0.0
                };
                *limit = fit_electric_limit(unit, slot, *limit, previous, budget)?;
            }
        }
    }
    let states = unit.states();
    let mut added_temperature = vec![0.0; states];
    let mut first = 0;
    while first < slots {
        let last = (first + HEAT_SEED_WINDOW_SLOTS).min(slots);
        let next_first = if last == slots {
            last
        } else {
            (first + last) / 2
        };
        let room =
            &unheated_room_c[first.min(unheated_room_c.len())..last.min(unheated_room_c.len())];
        let window_heat = trim_heat_window(
            unit,
            first,
            room,
            &target[first..last],
            top[first..last].to_vec(),
            &added_temperature,
        )?;
        heat[first..next_first].copy_from_slice(&window_heat[..next_first - first]);
        if next_first < slots {
            for (slot, &slot_heat) in heat.iter().enumerate().take(next_first).skip(first) {
                let carried = times_dynamics(unit, slot, &added_temperature);
                let gain = &unit.dynamics_b().as_slice()[slot * states..(slot + 1) * states];
                added_temperature = carried
                    .iter()
                    .zip(gain)
                    .map(|(&carried, &gain)| carried + gain * slot_heat)
                    .collect();
            }
        }
        first = next_first;
    }
    Ok(heat)
}

/// Trims the maximum heat within a seed window, including the effect of earlier heat
/// (`_trim_heat_window`); the window starts at slot `first` and has the length of `heat`.
///
/// The room and the target are read and broadcast as numpy does.
///
/// # Errors
///
/// numpy's `IndexError` for a room shorter than the window, its `ValueError`s and
/// `IndexError` for lengths of the room and the target that do not broadcast, in the order
/// of the reference; [`eos_scipy::NotPorted`] as a `RuntimeError` for a product OpenBLAS
/// computes in blocks, which a device of 2 or 3 states does not reach.
pub fn trim_heat_window(
    unit: &ThermalParams,
    first: usize,
    unheated_room_c: &[f64],
    target: &[f64],
    mut heat: Vec<f64>,
    added_temperature: &[f64],
) -> Result<Vec<f64>, Error> {
    let slots = heat.len();
    let states = unit.states();
    // Each column gives the change in later room temperatures from one watt in that slot.
    let mut room_gain = vec![0.0; slots * slots];
    let mut gain = vec![0.0; states * slots];
    let mut room_c = unheated_room_c.to_vec();
    let rooms = room_c.len();
    let mut added_temperature = added_temperature.to_vec();
    let dynamics_b = unit.dynamics_b().as_slice();
    for slot in 0..slots {
        let at = first + slot;
        added_temperature = times_dynamics(unit, at, &added_temperature);
        *room_c
            .get_mut(slot)
            .ok_or_else(|| Error::numpy_position(slot, 0, rooms))? += added_temperature[0];
        // gain[:, :slot] = dynamics_a @ gain[:, :slot]
        if slot == 1 {
            let column: Vec<f64> = (0..states).map(|state| gain[state * slots]).collect();
            for (state, value) in times_dynamics(unit, at, &column).into_iter().enumerate() {
                gain[state * slots] = value;
            }
        } else if slot >= 2 {
            let block = states * states;
            let matrix = &unit.dynamics_a().as_slice()[at * block..(at + 1) * block];
            let mut product = vec![0.0; states * slot];
            dgemm(
                slot,
                states,
                states,
                1.0,
                &gain,
                slots,
                matrix,
                states,
                0.0,
                &mut product,
                slot,
            )
            .map_err(|error| Error::Runtime(error.to_string()))?;
            for state in 0..states {
                gain[state * slots..state * slots + slot]
                    .copy_from_slice(&product[state * slot..(state + 1) * slot]);
            }
        }
        for state in 0..states {
            gain[state * slots + slot] = dynamics_b[at * states + state];
        }
        room_gain[slot * slots..slot * slots + slot + 1].copy_from_slice(&gain[..=slot]);
    }
    // room_c += np.einsum("ij,j->i", room_gain, heat)
    let added: Vec<f64> = (0..slots)
        .map(|slot| einsum_row(&room_gain[slot * slots..(slot + 1) * slots], &heat))
        .collect();
    broadcast::in_place(&[rooms], &[slots])?;
    for (index, room) in room_c.iter_mut().enumerate() {
        *room += broadcast::at1(&added, index);
    }
    let minimum = broadcast::map1(target, &room_c, np::minimum)?;
    for slot in 0..slots {
        if heat[slot] <= RUN_TOLERANCE_W {
            continue;
        }
        let response: Vec<f64> = (slot..slots)
            .map(|row| room_gain[row * slots + slot])
            .collect();
        let tail = |values: &[f64]| values[slot.min(values.len())..].to_vec();
        let slack = broadcast::map1(&tail(&room_c), &tail(&minimum), |room, minimum| {
            np::maximum(room - minimum, 0.0)
        })?;
        if slack.len() != response.len() {
            return Err(Error::index(format!(
                "boolean index did not match indexed array along axis 0; size of axis is {} \
                 but size of corresponding boolean axis is {}",
                slack.len(),
                response.len()
            )));
        }
        let removable = response
            .iter()
            .zip(&slack)
            .filter(|&(&response, _)| response > 0.0)
            .map(|(&response, &slack)| slack / response)
            .fold(heat[slot], np::minimum);
        heat[slot] -= removable;
        // room_c[slot:] -= removable * response
        let remaining = rooms.saturating_sub(slot);
        broadcast::in_place(&[remaining], &[response.len()])?;
        for offset in 0..remaining {
            room_c[slot + offset] -= removable * broadcast::at1(&response, offset);
        }
    }
    for value in &mut heat {
        if *value <= RUN_TOLERANCE_W {
            *value = 0.0;
        }
    }
    Ok(heat)
}

/// Returns whether the tuple `(a0, a1)` is greater than `(b0, b1)` in Python: the first
/// elements decide unless they are equal.
fn tuple_greater(a: (f64, f64), b: (f64, f64)) -> bool {
    if a.0 == b.0 { a.1 > b.1 } else { a.0 > b.0 }
}

/// Prepares a grid-charge start plan for batteries with a full-charge deadline.
///
/// One grid charge at a time (in the cheapest slots before the deadline, at every level),
/// the one that brings the highest state of charge up to the deadline (then the state at
/// its end) the highest is added, until the target is reached or no charge helps. By
/// default twelve rounds compare the sixteen cheapest free slots, then each remaining slot
/// is visited once in price order; automatic charging must not increase the input plan's
/// import excess in any slot. Either effort limit keeps the bounded search.
///
/// Returns `None` where the reference returns the plan it was given (the same object):
/// nothing was secured, or the repaired plan has more import excess.
///
/// # Errors
///
/// Those of the objective, [`simulate`], [`held_full_charge_soc`] and [`repair_plan`];
/// `IndexError` for a deadline that leaves no state, `ZeroDivisionError` for a battery
/// without capacity whose deadline is at the end, then `OverflowError("int too big to
/// convert")` for a hold window outside 64 bits (the compiled function's signed int),
/// each where the reference meets it while it measures a plan.
pub fn secure_full_charge(
    problem: &PlanningProblem,
    objective: &Objective<'_>,
    plan: &Plan,
    space: Option<&SearchSpace>,
    settings: Option<&SearchSettings>,
    candidate_slots: Option<i64>,
    rounds: Option<i64>,
) -> Result<Option<Plan>, Error> {
    let automatic = rounds.is_none() && candidate_slots.is_none();
    let width = candidate_slots.unwrap_or(16);
    let slots = problem.slots();
    let mut secured: Option<Plan> = None;
    let price = &problem.import_price_per_wh;
    let mut seed_excess: Option<Vec<f64>> = None;
    for battery in 0..problem.batteries.len() {
        let Some((target_pct, deadline)) = objective.full_charge_target(battery)? else {
            continue;
        };
        if !ac_charge_possible(problem, battery) {
            continue;
        }
        let last = py::min(deadline, slots as i128);
        let levels = positive_levels(&problem.batteries[battery].charge_rates);
        if automatic && seed_excess.is_none() && problem.grid.import_limit_w.is_some() {
            seed_excess = Some(simulate(problem, plan, 0, None, None, None)?.import_excess_wh);
        }
        let window = objective.full_charge_window(battery)?;
        let capacity = problem.batteries[battery].capacity_wh;
        // The highest state of charge up to the deadline, and the state at its end.
        let reach = |candidate: &Plan| -> Result<(f64, f64), Error> {
            let result = simulate(problem, candidate, 0, None, None, None)?;
            if let Some(seed) = &seed_excess
                && result
                    .import_excess_wh
                    .iter()
                    .zip(seed)
                    .any(|(&excess, &seed)| excess > seed + 1e-6)
            {
                return Ok((f64::NEG_INFINITY, f64::NEG_INFINITY));
            }
            let width = result.soc_pct.shape()[1];
            let row = &result.soc_pct.as_slice()[battery * width..(battery + 1) * width];
            let (start, stop) = slice_bounds(0, last + 1, width);
            let states = &row[start..stop];
            let mut end = *states.last().ok_or_else(|| Error::numpy_index(-1, 0, 0))?;
            let mut final_pct = f64::NAN;
            if deadline >= slots as i128 {
                // the state after the last slot counts as well
                final_pct = py::true_div(result.final_soc_wh[battery], capacity)? * 100.0;
                end = final_pct;
            }
            // With a hold window, the highest state held long enough counts. The compiled
            // function takes it as a signed int of 64 bits.
            let window = i64::try_from(window)
                .map_err(|_| eos_models::Error::Overflow("int too big to convert".to_owned()))?;
            let highest =
                held_full_charge_soc(&[], states, states.len() as i64, final_pct, window)?;
            Ok((highest, end))
        };
        let mut current = reach(secured.as_ref().unwrap_or(plan))?;
        let (start, stop) = slice_bounds(0, last, price.len());
        let cheapest = np::argsort_stable(&price[start..stop]);
        let mut comparisons_left = rounds.unwrap_or(12);
        let mut remaining = if automatic {
            cheapest.clone()
        } else {
            Vec::new()
        }
        .into_iter();
        let columns = plan.battery_grid_charge.shape()[1];
        let at = |slot: usize| battery * columns + slot;
        while current.0 < target_pct - 1e-6 {
            let base = secured.as_ref().unwrap_or(plan);
            let free: Vec<usize> = if comparisons_left > 0 {
                comparisons_left -= 1;
                let free: Vec<usize> = cheapest
                    .iter()
                    .copied()
                    .filter(|&slot| base.battery_grid_charge.as_slice()[at(slot)] == 0.0)
                    .collect();
                let (start, stop) = slice_bounds(0, i128::from(width), free.len());
                free[start..stop].to_vec()
            } else {
                let Some(slot) = remaining.next() else {
                    break;
                };
                if base.battery_grid_charge.as_slice()[at(slot)] != 0.0 {
                    continue;
                }
                vec![slot]
            };
            let mut best: Option<((f64, f64), Plan)> = None;
            for &slot in &free {
                for &level in &levels {
                    let mut trial = base.copy();
                    trial.battery_grid_charge.as_mut_slice()[at(slot)] = level;
                    // The battery holds its charge from here to the deadline.
                    let (from, to) = slice_bounds(slot as i128, last, columns);
                    trial.battery_discharge_limit.as_mut_slice()[at(from)..at(to)].fill(0.0);
                    trial.battery_export.as_mut_slice()[at(from)..at(to)].fill(0.0);
                    trial.battery_pv_charge.as_mut_slice()[at(slot)] = 1.0;
                    let value = reach(&trial)?;
                    if best
                        .as_ref()
                        .is_none_or(|(best, _)| tuple_greater(value, *best))
                    {
                        best = Some((value, trial));
                    }
                }
            }
            match best {
                Some((value, trial)) if tuple_greater(value, current) => {
                    current = value;
                    secured = Some(trial);
                }
                _ => comparisons_left = 0,
            }
        }
    }
    let Some(secured) = secured else {
        return Ok(None);
    };
    let secured = repair_plan(problem, &secured, space, settings)?;
    if let Some(seed) = &seed_excess {
        let result = simulate(problem, &secured, 0, None, None, None)?;
        if result
            .import_excess_wh
            .iter()
            .zip(seed)
            .any(|(&excess, &seed)| excess > seed + 1e-6)
        {
            return Ok(None);
        }
    }
    Ok(Some(secured))
}
