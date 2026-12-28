//! Moves that re-plan one device or a pair of storages against the rest of the house.
//!
//! Port of `search/moves.py`. A move builds the action tables and the state grid, runs the
//! compiled planner of [`crate::dpkernel`] (a thermal device: the linear program of
//! [`crate::heatplan`]) and returns a candidate plan. Whether the candidate is taken is
//! decided by the guard of the search with the exact objective, not here.
//!
//! The warnings the reference logs when a thermal move has no candidate are not ported.

use eos_kernel::problem::KernelArrays;
use eos_kernel::{Plan, PlanningProblem, SimulationResult};
use eos_numeric::{NdArray, np, py};
use eos_objective::objective::{
    N_VALUE_COLUMNS, Objective, VS_LOWER_WH, VS_UPPER_WH, stored_energy_value,
};

use crate::actions::{ActionTable, battery_actions, vehicle_actions};
use crate::broadcast;
use crate::dpkernel::{
    self, HeatLevels, House, Kern, Labels, Pair, Single, solve_pair, solve_single,
};
use crate::error::{Error, tuple_item};
use crate::heatplan::{self, HeatPrices};
use crate::settings::SearchSettings;

/// The module of the reference that logs the messages of this file.
const MODULE: &str = "optimization.search.moves";

/// Geometry column of a storage in a pair move: the lowest state \[Wh\].
pub const G_LOW: usize = 0;
/// Geometry column: the width of a cell \[Wh\].
pub const G_WIDTH: usize = 1;
/// Geometry column: the highest state \[Wh\].
pub const G_HIGH: usize = 2;
/// Geometry column: the target of a vehicle \[Wh\].
pub const G_TARGET: usize = 3;
/// Geometry column: the penalty of a missing Wh of the target \[EUR/Wh\].
pub const G_PENALTY: usize = 4;
/// Geometry column: 1 for a vehicle.
pub const G_VEHICLE: usize = 5;

/// Returns `np.unique` of float values: sorted, NaN last, equal values once and all NaN
/// as one (`equal_nan`).
///
/// The sort is stable, numpy's is not: of a `-0.0` and a `0.0` this keeps the one that
/// came first, numpy the one its sort puts first. No caller here passes both: the nodes
/// that join the grid of a move lie strictly between its bounds.
#[must_use]
pub fn unique(mut values: Vec<f64>) -> Vec<f64> {
    values.sort_by(|left, right| {
        left.partial_cmp(right)
            .unwrap_or_else(|| left.is_nan().cmp(&right.is_nan()))
    });
    values.dedup_by(|later, earlier| later == earlier || (later.is_nan() && earlier.is_nan()));
    values
}

/// Returns a numpy index of an axis of `size`, negative indices from the end.
fn axis_index(index: i64, axis: usize, size: usize) -> Result<usize, Error> {
    let wrapped = if index < 0 {
        index + size as i64
    } else {
        index
    };
    if (0..size as i64).contains(&wrapped) {
        Ok(wrapped as usize)
    } else {
        Err(Error::numpy_index(index, axis, size))
    }
}

/// Returns row `row` of a two-dimensional array.
fn row_of(array: &NdArray<f64>, row: usize) -> Result<&[f64], Error> {
    let (rows, width) = (array.shape()[0], array.shape()[1]);
    if row >= rows {
        return Err(Error::numpy_position(row, 0, rows));
    }
    Ok(&array.as_slice()[row * width..(row + 1) * width])
}

/// The constant data of the compiled planners, prepared once per problem: `MoveContext`.
#[derive(Debug)]
pub struct MoveContext<'a> {
    /// The planning task.
    pub problem: &'a PlanningProblem,
    /// The objective of the task.
    pub objective: &'a Objective<'a>,
    /// Control levels and effort limits.
    pub settings: &'a SearchSettings,
    /// The kernel arrays of the problem.
    pub kern: Kern<'a>,
    /// `(storages, slots)` availability of every storage.
    pub available: &'a NdArray<f64>,
    /// Number of batteries; storages from here on are vehicles.
    pub batteries: usize,
    /// Price of a Wh above the import limit \[EUR/Wh\].
    pub import_penalty_per_wh: f64,
    /// Slots the last heat plan was cut back in to the electric power limit.
    pub clipped_slots: usize,
}

impl<'a> MoveContext<'a> {
    /// Collects the kernel arrays and the one-slot constants.
    ///
    /// # Errors
    ///
    /// Those of [`PlanningProblem::kernel_arrays`].
    pub fn new(
        problem: &'a PlanningProblem,
        objective: &'a Objective<'a>,
        settings: &'a SearchSettings,
    ) -> Result<Self, Error> {
        let data: &'a KernelArrays = problem.kernel_arrays()?;
        Ok(Self {
            problem,
            objective,
            settings,
            kern: Kern::new(data),
            available: &data.storage_available,
            batteries: problem.batteries.len(),
            import_penalty_per_wh: objective.settings().import_limit_eur_per_kwh / 1000.0,
            clipped_slots: 0,
        })
    }

    /// Returns the arrays of the house the compiled planners take: `_plan_arrays` and the
    /// series of the problem, with the load and the states of a simulation.
    fn house<'h>(
        &'h self,
        plan: &'h Plan,
        sim: &'h SimulationResult,
        load: &'h [f64],
    ) -> House<'h> {
        House {
            batteries: self.batteries,
            pv: &self.problem.pv_wh,
            load,
            price: &self.problem.import_price_per_wh,
            tariff: &self.problem.feed_in_tariff_per_wh,
            available: self.available,
            soc_path: &sim.soc_wh,
            plan_grid: &plan.battery_grid_charge,
            plan_discharge: &plan.battery_discharge_limit,
            plan_pv: &plan.battery_pv_charge,
            plan_export: &plan.battery_export,
            plan_vehicle: &plan.vehicle_charge,
        }
    }

    /// Returns the load of the house: base, appliances and the thermal devices'
    /// electricity (`_load`). `without_thermal` leaves out one thermal device. The series
    /// are added as numpy adds them: a series of one value stands for every slot.
    ///
    /// # Errors
    ///
    /// numpy's `ValueError` for series whose lengths do not broadcast, in the order of the
    /// reference.
    pub fn load(
        &self,
        sim: &SimulationResult,
        without_thermal: Option<usize>,
    ) -> Result<Vec<f64>, Error> {
        let mut load = broadcast::map1(
            &self.problem.load_wh,
            &sim.appliance_wh,
            |base, appliance| base + appliance,
        )?;
        if let Some(thermal) = &sim.thermal {
            let electric = thermal.electric_wh();
            for device in 0..electric.shape()[0] {
                if Some(device) != without_thermal {
                    load = broadcast::map1(&load, row_of(electric, device)?, |load, electric| {
                        load + electric
                    })?;
                }
            }
        }
        Ok(load)
    }

    /// Returns the state of charge from which on a storage is not charged \[Wh\].
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a storage the problem does not have.
    pub fn full_wh(&self, storage: usize) -> Result<f64, Error> {
        let problem = self.problem;
        let unit = match storage.checked_sub(problem.batteries.len()) {
            None => &problem.batteries[storage],
            Some(vehicle) => tuple_item(&problem.vehicles, vehicle)?,
        };
        Ok(unit.max_soc_pct / 100.0 * unit.capacity_wh)
    }

    /// Returns the lowest and highest state of charge a storage can reach, `None` if it
    /// is fixed. A battery can start above its operating ceiling; its range then begins
    /// there.
    ///
    /// # Errors
    ///
    /// `IndexError` for a storage the problem does not have and for a simulation without
    /// slots (`soc_wh[storage, 0]`).
    pub fn storage_range(
        &self,
        storage: usize,
        sim: &SimulationResult,
    ) -> Result<Option<(f64, f64)>, Error> {
        let problem = self.problem;
        let start = |storage: usize| -> Result<f64, Error> {
            row_of(&sim.soc_wh, storage)?
                .first()
                .copied()
                .ok_or_else(|| Error::numpy_index(0, 1, 0))
        };
        let (unit, low, high) = if storage < self.batteries {
            let unit = &problem.batteries[storage];
            let low = unit.min_soc_pct / 100.0 * unit.capacity_wh;
            let low = py::min(low, start(storage)?);
            (unit, low, py::max(self.full_wh(storage)?, start(storage)?))
        } else {
            let unit = tuple_item(&problem.vehicles, storage - self.batteries)?;
            (unit, start(storage)?, self.full_wh(storage)?)
        };
        if unit.capacity_wh <= 0.0 || high - low < 1.0 {
            return Ok(None);
        }
        Ok(Some((low, high)))
    }

    /// Returns `(deadline, target_wh, penalty_per_wh)` of the target of a storage.
    ///
    /// A vehicle's charge target; for a battery the periodic full charge. The deadline is
    /// -1 for the end of the horizon, and the penalty per Wh is 0 where there is no target.
    ///
    /// # Errors
    ///
    /// Those of the accessors of the objective.
    pub fn target_penalty(&self, storage: usize) -> Result<(i128, f64, f64), Error> {
        let miss = self.objective.settings();
        if storage < self.batteries {
            let full = self.objective.full_charge_target(storage)?;
            let capacity = self.problem.batteries[storage].capacity_wh;
            let Some((pct, deadline)) = full.filter(|_| capacity.is_nan() || capacity > 0.0) else {
                return Ok((-1, 0.0, 0.0));
            };
            return Ok((
                deadline,
                pct / 100.0 * capacity,
                miss.full_charge_miss_eur_per_pct * 100.0 / capacity,
            ));
        }
        let index = storage - self.batteries;
        let target = self.objective.vehicle_target(index)?;
        let deadline = self.objective.vehicle_deadline(index)?.unwrap_or(-1);
        let capacity = tuple_item(&self.problem.vehicles, index)?.capacity_wh;
        let Some((pct, _)) = target.filter(|_| capacity.is_nan() || capacity > 0.0) else {
            return Ok((deadline, 0.0, 0.0));
        };
        let per_wh = miss.vehicle_miss_eur_per_pct * 100.0 / capacity;
        Ok((deadline, pct / 100.0 * capacity, per_wh))
    }

    /// Returns the reserve of a storage per slot start and at the end \[Wh\] and its
    /// price: empty for a vehicle or where no battery of the problem has a reserve.
    ///
    /// # Errors
    ///
    /// Those of the accessors of the objective.
    pub fn reserve(&self, storage: usize) -> Result<(Vec<f64>, f64), Error> {
        if storage >= self.batteries || !self.objective.has_reserve() {
            return Ok((Vec::new(), 0.0));
        }
        Ok((
            self.objective.reserve_wh(storage)?,
            self.objective.reserve_miss_per_wh(storage)?,
        ))
    }

    /// Returns the value of the energy of a storage, no rows for a battery or without
    /// value.
    ///
    /// # Errors
    ///
    /// `IndexError` for a vehicle the objective does not have.
    pub fn vehicle_value(&self, storage: usize) -> Result<NdArray<f64>, Error> {
        if storage < self.batteries {
            return Ok(NdArray::filled(&[0, N_VALUE_COLUMNS], 0.0));
        }
        Ok(self
            .objective
            .vehicle_value(storage - self.batteries)?
            .clone())
    }

    /// Returns the action table of a storage, thinned to `pair_levels` for a pair move.
    ///
    /// # Errors
    ///
    /// Those of [`battery_actions`] and [`vehicle_actions`].
    pub fn actions(
        &self,
        plan: &Plan,
        storage: usize,
        thinned: bool,
    ) -> Result<ActionTable, Error> {
        let count = thinned.then_some(self.settings.pair_levels);
        if storage < self.batteries {
            return battery_actions(
                self.problem,
                self.objective,
                self.settings,
                plan,
                storage,
                count,
            );
        }
        vehicle_actions(self.problem, plan, storage - self.batteries, count)
    }

    /// Returns the negative terminal credit of the final states, with the given states
    /// replaced in their order (a later entry of a storage wins, as in a dict).
    ///
    /// # Errors
    ///
    /// `IndexError` for a storage outside the final states, and those of
    /// [`Objective::terminal_credit`].
    pub fn terminal_energy(
        &self,
        final_soc_wh: &[f64],
        states: &[(usize, f64)],
    ) -> Result<f64, Error> {
        let mut final_soc = final_soc_wh.to_vec();
        for &(storage, value) in states {
            let size = final_soc.len();
            *final_soc
                .get_mut(storage)
                .ok_or_else(|| Error::numpy_position(storage, 0, size))? = value;
        }
        Ok(-self.objective.terminal_credit(&final_soc)?)
    }

    /// Re-plans one storage by dynamic programming over its state of charge.
    ///
    /// Returns the candidate plan, or `None` if the storage cannot change anything.
    ///
    /// # Errors
    ///
    /// Those of the parts: the accessors of the objective, the action table and
    /// [`solve_single`]; `ValueError` for a negative number of nodes.
    pub fn plan_single(
        &self,
        plan: &Plan,
        sim: &SimulationResult,
        storage: usize,
    ) -> Result<Option<Plan>, Error> {
        let Some((low, high)) = self.storage_range(storage, sim)? else {
            return Ok(None);
        };
        let settings = self.settings;
        let (mut deadline, mut target_wh, per_wh) = self.target_penalty(storage)?;
        let slots = self.problem.slots();
        // The full charge of a battery is counted as the objective counts it: the highest
        // state of charge up to the deadline, with the extra state "target reached so far".
        let (mut flag_target_wh, mut flag_last) = (0.0, 0);
        if storage < self.batteries && target_wh > 0.0 && per_wh > 0.0 {
            flag_target_wh = target_wh;
            flag_last = if deadline < 0 || deadline >= slots as i128 {
                slots as i64
            } else {
                deadline as i64
            };
            (deadline, target_wh) = (-1, 0.0);
        }
        let table = self.actions(plan, storage, false)?;
        let valid: i64 = table
            .valid
            .as_slice()
            .iter()
            .map(|&flag| i64::from(flag != 0))
            .sum();
        let effort = py::floor_div_int(settings.dp_transitions, py::max(valid, 1))?;
        let count = py::min(py::max(effort, settings.soc_nodes), settings.soc_nodes_max);
        let mut nodes = soc_grid(low, high, count)?;
        if deadline != -1 && low < target_wh && target_wh < high {
            nodes.push(target_wh);
            nodes = unique(nodes);
        }
        if flag_target_wh > 0.0 && low < flag_target_wh && flag_target_wh < high {
            nodes.push(flag_target_wh);
            nodes = unique(nodes);
        }
        let full = self.full_wh(storage)?;
        if low < full && full < high {
            nodes.push(full);
            nodes = unique(nodes);
        }
        // The penalty of the reserve changes its slope at the reserve: its levels are nodes.
        let (reserve_wh, reserve_per_wh) = self.reserve(storage)?;
        if !reserve_wh.is_empty() {
            let levels = unique(
                reserve_wh
                    .iter()
                    .copied()
                    .filter(|&wh| wh > low && wh < high)
                    .collect(),
            );
            nodes.extend(levels);
            nodes = unique(nodes);
        }
        // The value changes its slope at the bounds of its segments: they are nodes as well.
        let vehicle_value = self.vehicle_value(storage)?;
        let segments = vehicle_value.shape()[0];
        if segments > 0 {
            let kinks = vehicle_value
                .as_slice()
                .chunks(N_VALUE_COLUMNS)
                .flat_map(|row| [row[VS_LOWER_WH], row[VS_UPPER_WH]])
                .filter(|&kink| kink > low && kink < high);
            nodes.extend(kinks);
            nodes = unique(nodes);
        }
        let at_end = deadline == -1 || deadline >= slots as i128;
        let mut value_end = vec![0.0; nodes.len()];
        for (value, &node) in value_end.iter_mut().zip(&nodes) {
            if storage < self.batteries {
                *value = self.terminal_energy(&sim.final_soc_wh, &[(storage, node)])?;
            }
            if target_wh > 0.0 && at_end {
                *value += py::max(target_wh - node, 0.0) * per_wh;
            }
            if segments > 0 && at_end {
                *value -= stored_energy_value(&vehicle_value, node)?;
            }
            if !reserve_wh.is_empty() {
                let end = *reserve_wh
                    .get(slots)
                    .ok_or_else(|| Error::numpy_position(slots, 0, reserve_wh.len()))?;
                *value += py::max(end - node, 0.0) * reserve_per_wh;
            }
        }
        // A deadline at or after the end of the horizon is a penalty of the final state.
        let dp_deadline = if 0 < deadline && deadline < slots as i128 {
            deadline as i64
        } else {
            -1
        };
        let load = self.load(sim, None)?;
        let start = row_of(&sim.soc_wh, storage)?[0];
        let single = Single {
            storage,
            nodes: &nodes,
            value_end: &value_end,
            values: &table.values,
            valid: &table.valid,
            extra: &table.extra,
            low_wh: low,
            high_wh: full,
            deadline: dp_deadline,
            penalty_target_wh: target_wh,
            penalty_per_wh: per_wh,
            vehicle_value: &vehicle_value,
            import_penalty_per_wh: self.import_penalty_per_wh,
            soc_start: start,
            flag_target_wh,
            flag_last,
            reserve_wh: &reserve_wh,
            reserve_per_wh,
        };
        let mut chosen = NdArray::filled(&[slots, 4], 0.0);
        let value = solve_single(
            &self.kern,
            &self.house(plan, sim, &load),
            &single,
            &mut chosen,
        )?;
        if !value.is_finite() {
            return Ok(None);
        }
        Ok(Some(self.with_rows(plan, &[(storage, &chosen)])?))
    }

    /// Re-plans a thermal device as the exact solution of a linear program.
    ///
    /// The cost curve of the house at a dozen heat levels is computed against the current
    /// plans of the other devices ([`dpkernel::thermal_cost_curve`]) and
    /// [`heatplan::plan_heat`] solves the heat against it. `time_limit_s` bounds the
    /// solver. [`Self::clipped_slots`] is set to the number of slots the cut back to the
    /// electric power limit changed.
    ///
    /// Returns the candidate plan, or `None` if the device can never run, the simulation
    /// has no thermal result or the program fails.
    ///
    /// # Errors
    ///
    /// Those of the parts: [`heatplan::heat_levels`], [`dpkernel::thermal_cost_curve`],
    /// the objective, [`heatplan::plan_heat`] and the check of the heat.
    pub fn plan_thermal(
        &mut self,
        plan: &Plan,
        sim: &SimulationResult,
        device: usize,
        time_limit_s: Option<f64>,
    ) -> Result<Option<Plan>, Error> {
        let problem = self.problem;
        let unit = tuple_item(&problem.thermal, device)?;
        let (levels, counts) = heatplan::heat_levels(unit)?;
        let Some(thermal) = &sim.thermal else {
            eos_log::warning!(
                MODULE,
                "The heat plan of device {device} has no simulation to plan against."
            );
            return Ok(None); // no thermal result to plan against: no candidate
        };
        let storages = sim.soc_wh.shape()[0];
        let mut final_soc =
            NdArray::try_filled(&[problem.slots(), levels.shape()[1], 2, storages], 0.0)?;
        let load = self.load(sim, None)?;
        let data = unit.arrays();
        let heat = HeatLevels {
            data: &data,
            levels: &levels,
            counts: &counts,
            import_penalty_per_wh: self.import_penalty_per_wh,
            current_wh: row_of(thermal.electric_wh(), device)?,
        };
        let mut curve = dpkernel::thermal_cost_curve(
            &self.kern,
            &self.house(plan, sim, &load),
            &heat,
            &mut final_soc,
        )?;
        self.add_end_value(&mut curve, &final_soc)?;
        let (comfort_price, protection_price) = self.objective.thermal_prices();
        let prices = HeatPrices {
            comfort_price,
            protection_price,
            heat_value_per_wh: self.objective.heat_value_per_wh(device)?,
        };
        let Some((heat, clipped)) =
            heatplan::plan_heat(unit, &levels, &counts, &curve, &prices, time_limit_s)?
        else {
            return Ok(None);
        };
        self.clipped_slots = clipped;
        if unit
            .unsupported_heat(&heat)?
            .iter()
            .any(|&unsupported| unsupported)
        {
            eos_log::warning!(
                MODULE,
                "The heat plan of device {device} is not finite or above the table."
            );
            return Ok(None); // the simulation cannot take it: no candidate
        }
        let mut candidate = plan.copy();
        let (shape, row) = broadcast::item_mut(&mut candidate.thermal_heat_w, device)?;
        broadcast::assign((&shape, row), (&[heat.len()], &heat))?;
        Ok(Some(candidate))
    }

    /// Adds the end value of the battery energy to the computed (finite) entries of a heat
    /// cost curve (`_add_end_value`), in the order of the entries:
    /// `curve[computed] -= terminal_credit_many(final_soc[computed])` with the boolean mask
    /// `computed = np.isfinite(curve)` of the leading axes of `final_soc`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError`s of the mask (more axes than `final_soc` has, an axis whose
    /// length differs and is not zero), those of [`Objective::terminal_credit_many`], and numpy's
    /// `ValueError` for credits that do not broadcast to the computed entries.
    pub fn add_end_value(
        &self,
        curve: &mut NdArray<f64>,
        final_soc: &NdArray<f64>,
    ) -> Result<(), Error> {
        let masked = curve.shape().len();
        let rank = final_soc.shape().len();
        if masked > rank {
            return Err(broadcast::too_many_indices(rank, masked));
        }
        for (axis, (&length, &size)) in curve.shape().iter().zip(final_soc.shape()).enumerate() {
            // numpy skips an axis of length zero (the mask is then empty) and checks the
            // later axes.
            if length != size && length != 0 {
                return Err(Error::index(format!(
                    "boolean index did not match indexed array along axis {axis}; size of axis \
                     is {size} but size of corresponding boolean axis is {length}"
                )));
            }
        }
        let rest = &final_soc.shape()[masked..];
        let width: usize = if rest.contains(&0) {
            0
        } else {
            rest.iter().product()
        };
        let computed: Vec<usize> = (0..curve.len())
            .filter(|&entry| curve.as_slice()[entry].is_finite())
            .collect();
        let mut rows = Vec::with_capacity(computed.len() * width);
        for &entry in &computed {
            rows.extend_from_slice(&final_soc.as_slice()[entry * width..(entry + 1) * width]);
        }
        let mut shape = vec![computed.len()];
        shape.extend_from_slice(rest);
        let rows = NdArray::from_vec(&shape, rows).expect("shape of the rows");
        let credit = self.objective.terminal_credit_many(&rows)?;
        let target = [computed.len()];
        broadcast::in_place(&target, credit.shape())?;
        for (position, &entry) in broadcast::positions(&target).zip(&computed) {
            curve.as_mut_slice()[entry] -=
                credit.as_slice()[broadcast::offset(&position, credit.shape())];
        }
        Ok(())
    }

    /// Re-plans two storages together with labels on the product of their state grids.
    ///
    /// # Errors
    ///
    /// Those of the parts: the accessors of the objective, the action tables and
    /// [`solve_pair`], an index of the labels outside the tables.
    pub fn plan_pair(
        &self,
        plan: &Plan,
        sim: &SimulationResult,
        first: usize,
        second: usize,
    ) -> Result<Option<Plan>, Error> {
        let ranges = [
            self.storage_range(first, sim)?,
            self.storage_range(second, sim)?,
        ];
        let [Some(range_a), Some(range_b)] = ranges else {
            return Ok(None);
        };
        let settings = self.settings;
        let slots = self.problem.slots();
        let members = [first, second];
        let mut geometry = NdArray::filled(&[2, 6], 0.0);
        let mut deadlines = [-1_i64; 2];
        let mut final_penalty = [false; 2]; // the vehicle's target is checked after the last slot
        let mut final_value = [false; 2]; // the vehicle's value counts after the last slot
        let values = [self.vehicle_value(first)?, self.vehicle_value(second)?];
        let reserves = [self.reserve(first)?, self.reserve(second)?];
        let reserve_columns = if reserves.iter().any(|(wh, _)| !wh.is_empty()) {
            slots + 1
        } else {
            0
        };
        let mut reserve_wh = NdArray::filled(&[2, reserve_columns], 0.0);
        if reserve_columns > 0 {
            for (row, (wh, _)) in reserves.iter().enumerate() {
                if wh.len() > reserve_columns {
                    return Err(Error::value(format!(
                        "could not broadcast input array from shape ({},) into shape ({reserve_columns},)",
                        wh.len()
                    )));
                }
                reserve_wh.as_mut_slice()[row * reserve_columns..row * reserve_columns + wh.len()]
                    .copy_from_slice(wh);
            }
        }
        let reserve_per_wh = [reserves[0].1, reserves[1].1];
        let most = values.iter().map(|rows| rows.shape()[0]).max().unwrap_or(0);
        let mut vehicle_values = NdArray::filled(&[2, most, N_VALUE_COLUMNS], 0.0);
        for (row, &storage) in members.iter().enumerate() {
            let block = most * N_VALUE_COLUMNS;
            let given = values[row].as_slice();
            vehicle_values.as_mut_slice()[row * block..row * block + given.len()]
                .copy_from_slice(given);
            let (low, high) = [range_a, range_b][row];
            let geometry_row = &mut geometry.as_mut_slice()[row * 6..(row + 1) * 6];
            geometry_row[G_LOW] = low;
            geometry_row[G_HIGH] = self.full_wh(storage)?;
            geometry_row[G_WIDTH] = py::true_div(high - low, settings.pair_cells as f64)?;
            if storage >= self.batteries {
                let (deadline, target_wh, per_wh) = self.target_penalty(storage)?;
                geometry_row[G_VEHICLE] = 1.0;
                geometry_row[G_TARGET] = target_wh;
                geometry_row[G_PENALTY] = per_wh;
                deadlines[row] = if 0 < deadline && deadline < slots as i128 {
                    deadline as i64
                } else {
                    -1
                };
                let at_end = deadline == -1 || deadline >= slots as i128;
                final_penalty[row] = target_wh > 0.0 && at_end;
                final_value[row] = values[row].shape()[0] > 0 && at_end;
            }
        }
        let tables = [
            self.actions(plan, first, true)?,
            self.actions(plan, second, true)?,
        ];
        // Python ints: the square of a corridor of 2^31 cells is beyond 64 bits, which
        // numpy refuses as a dimension; beyond i128 it is as far beyond.
        let width = 2 * i128::from(settings.pair_corridor) + 1;
        let labels = width.checked_mul(width).unwrap_or(i128::MAX);
        let shape = [slots as i128 + 1, labels];
        let mut found = Labels {
            cost: NdArray::try_filled_signed(&shape, f64::INFINITY)?,
            a: NdArray::try_filled_signed(&shape, 0.0)?,
            b: NdArray::try_filled_signed(&shape, 0.0)?,
            back_label: NdArray::try_filled_signed(&shape, 0)?,
            back_action_a: NdArray::try_filled_signed(&shape, 0)?,
            back_action_b: NdArray::try_filled_signed(&shape, 0)?,
        };
        let labels = found.cost.shape()[1];
        let load = self.load(sim, None)?;
        let pair = Pair {
            storage_a: first,
            storage_b: second,
            soc_final: &sim.final_soc_wh,
            values_a: &tables[0].values,
            valid_a: &tables[0].valid,
            extra_a: &tables[0].extra,
            values_b: &tables[1].values,
            valid_b: &tables[1].valid,
            extra_b: &tables[1].extra,
            geometry: &geometry,
            corridor: settings.pair_corridor,
            deadlines: &deadlines,
            vehicle_values: &vehicle_values,
            import_penalty_per_wh: self.import_penalty_per_wh,
            reserve_wh: &reserve_wh,
            reserve_per_wh: &reserve_per_wh,
        };
        solve_pair(&self.kern, &self.house(plan, sim, &load), &pair, &mut found)?;
        let (mut best_label, mut best_total) = (-1_i64, f64::INFINITY);
        let last = slots * labels;
        for label in 0..labels {
            let cost = found.cost.as_slice()[last + label];
            if !cost.is_finite() {
                continue;
            }
            let (state_a, state_b) = (
                found.a.as_slice()[last + label],
                found.b.as_slice()[last + label],
            );
            // `finals = {first: a, second: b}`: one entry, b, if both are one storage
            let final_of = |storage: usize| if storage == second { state_b } else { state_a };
            let mut total = cost
                + self
                    .terminal_energy(&sim.final_soc_wh, &[(first, state_a), (second, state_b)])?;
            for (row, &storage) in members.iter().enumerate() {
                let geometry_row = &geometry.as_slice()[row * 6..(row + 1) * 6];
                if final_penalty[row] {
                    let missing = py::max(geometry_row[G_TARGET] - final_of(storage), 0.0);
                    total += missing * geometry_row[G_PENALTY];
                }
                if final_value[row] {
                    total -= stored_energy_value(&values[row], final_of(storage))?;
                }
                if reserve_columns > 0 {
                    let end = reserve_wh.as_slice()[row * reserve_columns + slots];
                    let missing = py::max(end - final_of(storage), 0.0);
                    total += missing * reserve_per_wh[row];
                }
            }
            if total < best_total {
                (best_total, best_label) = (total, label as i64);
            }
        }
        if best_label < 0 {
            return Ok(None);
        }
        let mut rows = [
            NdArray::filled(&[slots, 4], 0.0),
            NdArray::filled(&[slots, 4], 0.0),
        ];
        let mut label = best_label;
        let backs = [&found.back_action_a, &found.back_action_b];
        for slot in (1..=slots).rev() {
            let column = axis_index(label, 1, labels)?;
            for (member, rows) in rows.iter_mut().enumerate() {
                let values = &tables[member].values;
                let actions = values.shape()[1];
                let action =
                    axis_index(backs[member].as_slice()[slot * labels + column], 1, actions)?;
                let start = ((slot - 1) * actions + action) * 4;
                rows.as_mut_slice()[(slot - 1) * 4..slot * 4]
                    .copy_from_slice(&values.as_slice()[start..start + 4]);
            }
            label = found.back_label.as_slice()[slot * labels + column];
        }
        let [rows_a, rows_b] = &rows;
        Ok(Some(
            self.with_rows(plan, &[(first, rows_a), (second, rows_b)])?,
        ))
    }

    /// Returns a copy of `plan` with the chosen rows of the given storages, in their
    /// order (`_with_rows`).
    fn with_rows(&self, plan: &Plan, rows: &[(usize, &NdArray<f64>)]) -> Result<Plan, Error> {
        let mut candidate = plan.copy();
        for &(storage, chosen) in rows {
            let column = |index: usize| -> Vec<f64> {
                chosen.as_slice().chunks(4).map(|row| row[index]).collect()
            };
            let put =
                |array: &mut NdArray<f64>, row: usize, values: Vec<f64>| -> Result<(), Error> {
                    let (rows, width) = (array.shape()[0], array.shape()[1]);
                    if row >= rows {
                        return Err(Error::numpy_position(row, 0, rows));
                    }
                    array.as_mut_slice()[row * width..(row + 1) * width].copy_from_slice(&values);
                    Ok(())
                };
            if storage < self.batteries {
                put(&mut candidate.battery_grid_charge, storage, column(0))?;
                put(&mut candidate.battery_discharge_limit, storage, column(1))?;
                put(&mut candidate.battery_pv_charge, storage, column(2))?;
                put(&mut candidate.battery_export, storage, column(3))?;
            } else {
                put(
                    &mut candidate.vehicle_charge,
                    storage - self.batteries,
                    column(0),
                )?;
            }
        }
        Ok(candidate)
    }
}

/// Returns `np.linspace(low, high, count)` with numpy 2.4.6's checks of the count.
///
/// numpy makes `np.arange(0, count, dtype=float)` first, whose length is the count as a
/// float: a count that rounds to 2^63 or more gives an empty arange (from
/// 9223372036854775296 on, measured), and `y[-1] = stop` then fails on it. Below that
/// the arange is created as `np.zeros` is ([`NdArray::try_filled`]): from a float length
/// of 2^60 on it is too big, above [`eos_numeric::MEMORY_BOUND`] bytes its outcome depends
/// on the machine.
///
/// # Errors
///
/// numpy's `ValueError` for a negative count, `IndexError("index -1 is out of bounds for
/// axis 0 with size 0")` for the empty arange and what [`NdArray::try_filled`] returns.
fn soc_grid(low: f64, high: f64, count: i64) -> Result<Vec<f64>, Error> {
    let Ok(samples) = usize::try_from(count) else {
        return Err(Error::value(format!(
            "Number of samples, {count}, must be non-negative."
        )));
    };
    #[allow(clippy::cast_precision_loss)]
    let length = count as f64;
    if length >= 9_223_372_036_854_775_808.0 {
        return Err(Error::numpy_index(-1, 0, 0));
    }
    #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
    let length = length as usize;
    // The arange of numpy: checked (and reserved) before the grid is made.
    drop(NdArray::<f64>::try_filled(&[length], 0.0)?);
    Ok(np::linspace(low, high, samples))
}
