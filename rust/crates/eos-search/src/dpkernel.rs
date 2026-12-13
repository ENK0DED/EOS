//! Compiled planning of one storage or of a pair of storages against the rest of the house.
//!
//! Port of `akkudoktoreos/optimization/search/dpkernel.py`, compiled code of the reference
//! (`@njit`). The slot physics is the kernel's own ([`eos_kernel::core::run_plan`] on a
//! one-slot problem): in each slot the other devices keep their planned controls and their
//! states of charge of the current plan, only the planned storages vary.
//!
//! The compiled reference does not check an index. The port checks the shapes of its
//! arguments against each other first and returns [`eos_models::Error::Undefined`] for
//! arrays that do not fit (the moves always pass arrays that fit), see `rust/PORTING.md`.

use eos_kernel::core::{
    KernelInputs, N_DEVICE, N_SERIES, N_TOTALS, PlanArrays, TO_BALANCE, TO_IMPORT_EXCESS, run_plan,
};
use eos_kernel::problem::KernelArrays;
use eos_models::thermal::{ThermalArrays, thermal_electric_wh};
use eos_numeric::{NdArray, View2, njit, py};
use eos_objective::objective::stored_energy_value;
use eos_objective::terminalvalue::interpolate;

use crate::error::Error;

/// The constant arrays of the kernel: the `kern` tuple of the reference
/// (`moves.py:MoveContext.kern`), `K_*` of `dpkernel.py`.
#[derive(Debug, Clone)]
pub struct Kern<'a> {
    /// The arrays of the problem (`K_CONSTANTS_FIRST` and the tables).
    pub data: &'a KernelArrays,
    /// The constants of every slot but slot 0 (`K_CONSTANTS_REST`): the first slot
    /// fraction is 1.
    pub constants_rest: Vec<f64>,
}

impl<'a> Kern<'a> {
    /// Returns the kernel arrays of a problem with the constants of the later slots.
    ///
    /// Port of the part of `moves.py:MoveContext.__init__` that builds `kern`.
    #[must_use]
    pub fn new(data: &'a KernelArrays) -> Self {
        let mut constants_rest = data.constants.clone();
        if let Some(fraction) = constants_rest.get_mut(1) {
            *fraction = 1.0; // first_slot_fraction applies to slot 0 only
        }
        Self {
            data,
            constants_rest,
        }
    }
}

/// The house the planned storages run in: the forecasts and the current plan of all
/// devices, the arguments `batteries` to `plan_vehicle` of the reference.
#[derive(Debug, Clone, Copy)]
pub struct House<'a> {
    /// Number of batteries.
    pub batteries: usize,
    /// PV energy per slot \[Wh\].
    pub pv: &'a [f64],
    /// Base plus appliance (and thermal) load per slot \[Wh\].
    pub load: &'a [f64],
    /// Import price per slot \[EUR/Wh\].
    pub price: &'a [f64],
    /// Feed-in tariff per slot \[EUR/Wh\].
    pub tariff: &'a [f64],
    /// Plug-in state per storage and slot.
    pub available: &'a NdArray<f64>,
    /// State of charge of all storages at the start of each slot \[Wh\], current plan.
    pub soc_path: &'a NdArray<f64>,
    /// Current plan: grid charge levels of the batteries.
    pub plan_grid: &'a NdArray<f64>,
    /// Current plan: discharge ceilings.
    pub plan_discharge: &'a NdArray<f64>,
    /// Current plan: PV charging.
    pub plan_pv: &'a NdArray<f64>,
    /// Current plan: export levels.
    pub plan_export: &'a NdArray<f64>,
    /// Current plan: vehicle charge levels.
    pub plan_vehicle: &'a NdArray<f64>,
}

impl House<'_> {
    fn slots(&self) -> usize {
        self.pv.len()
    }

    fn storages(&self) -> usize {
        self.soc_path.shape()[0]
    }

    /// Checks that the arrays fit each other, as the compiled reference assumes.
    fn check(&self) -> Result<(), Error> {
        let slots = self.slots();
        let storages = self.storages();
        let vehicles = storages.checked_sub(self.batteries);
        let fits = self.load.len() >= slots
            && self.price.len() >= slots
            && self.tariff.len() >= slots
            && vehicles.is_some()
            && self.available.shape().len() == 2
            && self.available.shape()[0] == storages
            && self.available.shape()[1] >= slots
            && self.soc_path.shape().len() == 2
            && self.soc_path.shape()[1] >= slots
            && [
                self.plan_grid,
                self.plan_discharge,
                self.plan_pv,
                self.plan_export,
            ]
            .iter()
            .all(|plan| {
                plan.shape().len() == 2
                    && plan.shape()[0] == self.batteries
                    && plan.shape()[1] >= slots
            })
            && self.plan_vehicle.shape().len() == 2
            && Some(self.plan_vehicle.shape()[0]) == vehicles
            && self.plan_vehicle.shape()[1] >= slots;
        if fits {
            Ok(())
        } else {
            Err(undefined("the arrays of the house do not fit each other"))
        }
    }
}

/// Returns the error of a read outside an array of compiled code.
fn undefined(what: &str) -> Error {
    eos_models::Error::Undefined(format!(
        "{what}: compiled code reads or writes outside them"
    ))
    .into()
}

/// The arrays of the one-slot problem (appliances are folded into the load), the tuple
/// `O_*` of the reference in its order.
///
/// Port of `dpkernel.py:make_one_slot_arrays` ([`OneSlot::new`]).
#[derive(Debug, Clone, PartialEq)]
pub struct OneSlot {
    /// `O_PV`, `(1,)`.
    pub pv: [f64; 1],
    /// `O_LOAD`, `(1,)`.
    pub load: [f64; 1],
    /// `O_PRICE`, `(1,)`.
    pub price: [f64; 1],
    /// `O_TARIFF`, `(1,)`.
    pub tariff: [f64; 1],
    /// `O_AVAILABLE`, `(storages, 1)` of ones.
    pub available: NdArray<f64>,
    /// `O_RUN_ENERGY`, `(0, 1)`.
    pub run_energy: NdArray<f64>,
    /// `O_RUN_SLOTS`, `(0,)` int64.
    pub run_slots: NdArray<i64>,
    /// `O_PINNED`, `(0, 1)`.
    pub pinned: NdArray<f64>,
    /// `O_GRID`, `(batteries, 1)`.
    pub grid: NdArray<f64>,
    /// `O_DISCHARGE`, `(batteries, 1)`.
    pub discharge: NdArray<f64>,
    /// `O_PV_CHARGE`, `(batteries, 1)`.
    pub pv_charge: NdArray<f64>,
    /// `O_EXPORT`, `(batteries, 1)`.
    pub export: NdArray<f64>,
    /// `O_VEHICLE`, `(vehicles, 1)`.
    pub vehicle: NdArray<f64>,
    /// `O_STARTS`, `(0, 1)` int64.
    pub starts: NdArray<i64>,
    /// `O_SERIES`, `(N_SERIES, 1)`.
    pub series: NdArray<f64>,
    /// `O_DEVICE`, `(storages, N_DEVICE, 1)`.
    pub device: NdArray<f64>,
    /// `O_TOTALS`, `(N_TOTALS,)`.
    pub totals: [f64; N_TOTALS],
    /// `O_FLOOR`, `(storages, 1)`.
    pub floor: NdArray<f64>,
}

impl OneSlot {
    /// Allocates the arrays of the one-slot problem.
    ///
    /// # Errors
    ///
    /// For more batteries than storages, where the reference fails to allocate an array of
    /// negative length (`ValueError`, see the case).
    pub fn new(storages: usize, batteries: usize) -> Result<Self, Error> {
        let Some(vehicles) = storages.checked_sub(batteries) else {
            return Err(Error::value("negative dimensions not allowed"));
        };
        Ok(Self {
            pv: [0.0],
            load: [0.0],
            price: [0.0],
            tariff: [0.0],
            available: NdArray::try_filled(&[storages, 1], 1.0)?,
            run_energy: NdArray::try_filled(&[0, 1], 0.0)?,
            run_slots: NdArray::try_filled(&[0], 0)?,
            pinned: NdArray::try_filled(&[0, 1], 0.0)?,
            grid: NdArray::try_filled(&[batteries, 1], 0.0)?,
            discharge: NdArray::try_filled(&[batteries, 1], 0.0)?,
            pv_charge: NdArray::try_filled(&[batteries, 1], 0.0)?,
            export: NdArray::try_filled(&[batteries, 1], 0.0)?,
            vehicle: NdArray::try_filled(&[vehicles, 1], 0.0)?,
            starts: NdArray::try_filled(&[0, 1], 0)?,
            series: NdArray::try_filled(&[N_SERIES, 1], 0.0)?,
            device: NdArray::try_filled(&[storages, N_DEVICE, 1], 0.0)?,
            totals: [0.0; N_TOTALS],
            floor: NdArray::try_filled(&[storages, 1], 0.0)?,
        })
    }

    /// Copies the data and the planned controls of `slot` into the one-slot arrays.
    ///
    /// Port of `dpkernel.py:_load_slot`.
    fn load_slot(&mut self, slot: usize, house: &House<'_>) {
        self.pv[0] = house.pv[slot];
        self.load[0] = house.load[slot];
        self.price[0] = house.price[slot];
        self.tariff[0] = house.tariff[slot];
        for storage in 0..house.available.shape()[0] {
            self.available[[storage, 0]] = house.available[[storage, slot]];
        }
        for battery in 0..house.plan_grid.shape()[0] {
            self.grid[[battery, 0]] = house.plan_grid[[battery, slot]];
            self.discharge[[battery, 0]] = house.plan_discharge[[battery, slot]];
            self.pv_charge[[battery, 0]] = house.plan_pv[[battery, slot]];
            self.export[[battery, 0]] = house.plan_export[[battery, slot]];
        }
        for vehicle in 0..house.plan_vehicle.shape()[0] {
            self.vehicle[[vehicle, 0]] = house.plan_vehicle[[vehicle, slot]];
        }
    }

    /// Puts the controls of an action into the one-slot arrays for `storage`.
    ///
    /// Port of `dpkernel.py:_set_action`.
    fn set_action(&mut self, storage: usize, batteries: usize, action: &[f64]) {
        if storage < batteries {
            self.grid[[storage, 0]] = action[0];
            self.discharge[[storage, 0]] = action[1];
            self.pv_charge[[storage, 0]] = action[2];
            self.export[[storage, 0]] = action[3];
        } else {
            self.vehicle[[storage - batteries, 0]] = action[0];
        }
    }

    /// Simulates one slot; returns its balance plus the penalty of the import above the
    /// limit.
    ///
    /// Port of `dpkernel.py:_run_slot`.
    fn run_slot(
        &mut self,
        kern: &Kern<'_>,
        slot: usize,
        soc: &mut [f64],
        batteries: usize,
        import_penalty_per_wh: f64,
    ) -> Result<f64, Error> {
        let data = kern.data;
        for storage in 0..data.storage_floor.shape()[0] {
            self.floor[[storage, 0]] = data.storage_floor[[storage, slot]];
        }
        let constants = if slot == 0 {
            &data.constants
        } else {
            &kern.constants_rest
        };
        let inputs = KernelInputs {
            constants,
            pv: &self.pv,
            load: &self.load,
            price: &self.price,
            tariff: &self.tariff,
            load_axis: data.load_axis,
            load_levels: data.load_levels,
            load_values: data.load_values,
            s_fields: &data.storage_fields,
            s_tables: &data.storage_tables,
            s_rates: &data.storage_rates,
            s_available: &self.available,
            s_floor: &self.floor,
            batteries,
            i_fields: &data.inverter_fields,
            curve_x: &data.curve_x,
            curve_y: &data.curve_y,
            run_energy: &self.run_energy,
            run_slots: &self.run_slots,
            pinned: &self.pinned,
        };
        let plan = PlanArrays {
            plan_grid_charge: View2::of(&self.grid),
            plan_discharge_limit: View2::of(&self.discharge),
            plan_pv_charge: View2::of(&self.pv_charge),
            plan_export: View2::of(&self.export),
            plan_vehicle_charge: View2::of(&self.vehicle),
            plan_starts: View2::of(&self.starts),
        };
        run_plan(
            0,
            soc,
            &inputs,
            &plan,
            &mut self.series,
            &mut self.device,
            &mut self.totals,
            None,
            f64::INFINITY,
        )?;
        Ok(self.totals[TO_BALANCE] + self.totals[TO_IMPORT_EXCESS] * import_penalty_per_wh)
    }
}

/// Returns false for an action that cannot change anything in this state (or must not).
///
/// Port of `dpkernel.py:_usable`.
#[must_use]
pub fn usable(action: &[f64], state: f64, low_wh: f64, high_wh: f64, is_vehicle: bool) -> bool {
    if is_vehicle {
        return action[0] <= 0.0 || state < high_wh - 1e-6;
    }
    if state >= high_wh - 1e-6 && action[0] > 0.0 {
        return false;
    }
    if state <= low_wh + 1e-6 && (action[1] > 0.0 || action[3] > 0.0) {
        return false;
    }
    true
}

/// The arguments of [`solve_single`] beside the house: the storage, its state grid, its
/// action table and its targets (`storage`, `nodes` to `reserve_per_wh` of the reference).
#[derive(Debug, Clone, Copy)]
pub struct Single<'a> {
    /// Index of the storage (batteries first).
    pub storage: usize,
    /// States of charge of the grid, ascending \[Wh\].
    pub nodes: &'a [f64],
    /// Value of each node after the last slot (negative credit plus penalties).
    pub value_end: &'a [f64],
    /// Action table `(slots, actions, 4)`.
    pub values: &'a NdArray<f64>,
    /// Validity of the actions `(slots, actions)`.
    pub valid: &'a NdArray<u8>,
    /// Cost of the actions not in the simulation `(slots, actions)`.
    pub extra: &'a NdArray<f64>,
    /// Lowest usable state of charge \[Wh\].
    pub low_wh: f64,
    /// Highest state of charge \[Wh\].
    pub high_wh: f64,
    /// Slot at whose start a vehicle must have reached its target; -1 for none.
    pub deadline: i64,
    /// Target energy of the vehicle \[Wh\].
    pub penalty_target_wh: f64,
    /// Penalty of a missing Wh at the deadline \[EUR\].
    pub penalty_per_wh: f64,
    /// Value of the energy of a vehicle at the deadline; no rows for none.
    pub vehicle_value: &'a NdArray<f64>,
    /// Penalty of import above the limit \[EUR/Wh\].
    pub import_penalty_per_wh: f64,
    /// State of charge at the start of the horizon \[Wh\].
    pub soc_start: f64,
    /// Full charge target of a battery \[Wh\], 0 for none.
    pub flag_target_wh: f64,
    /// Last slot start (position) that counts for the full charge, at most `slots`.
    pub flag_last: i64,
    /// Reserve of a battery per slot start and for the end \[Wh\]; empty for none.
    pub reserve_wh: &'a [f64],
    /// Penalty of a missing Wh of the reserve at one slot start \[EUR\].
    pub reserve_per_wh: f64,
}

/// Returns the action `(4,)` of a table at a slot.
fn action_of(values: &NdArray<f64>, slot: usize, action: usize) -> &[f64] {
    let actions = values.shape()[1];
    let start = (slot * actions + action) * 4;
    &values.as_slice()[start..start + 4]
}

/// Returns a row of an array of two dimensions.
fn row_of(values: &NdArray<f64>, row: usize) -> &[f64] {
    let width = values.shape()[1];
    &values.as_slice()[row * width..(row + 1) * width]
}

/// Checks the shape of an action table and its validity and cost against the slots.
fn check_table(
    values: &NdArray<f64>,
    valid: &NdArray<u8>,
    extra: &NdArray<f64>,
    slots: usize,
) -> Result<usize, Error> {
    let shape = values.shape();
    let actions = if shape.len() == 3 { shape[1] } else { 0 };
    let fits = shape.len() == 3
        && shape[0] >= slots
        && shape[2] == 4
        && valid.shape().len() == 2
        && valid.shape()[0] >= slots
        && valid.shape()[1] == actions
        && extra.shape().len() == 2
        && extra.shape()[0] >= slots
        && extra.shape()[1] == actions;
    if fits {
        Ok(actions)
    } else {
        Err(undefined("the action table does not fit the slots"))
    }
}

/// Returns `py::max(x, 0.0)`.
fn positive(x: f64) -> f64 {
    py::max(x, 0.0)
}

/// Returns whether a slot index equals a deadline of the reference (an int).
fn is_slot(slot: usize, deadline: i64) -> bool {
    i64::try_from(slot).is_ok_and(|slot| slot == deadline)
}

/// Plans one storage; writes the chosen action per slot into `chosen` and returns its
/// value.
///
/// Port of `dpkernel.py:solve_single`: a backward dynamic programme over the nodes, with
/// the extra layer "full charge not yet reached" up to `flag_last`, then a forward pass from
/// the true state that evaluates all actions again.
///
/// # Errors
///
/// What [`run_plan`], [`interpolate`] and [`stored_energy_value`] return;
/// [`eos_models::Error::Undefined`] for arrays that do not fit each other.
pub fn solve_single(
    kern: &Kern<'_>,
    house: &House<'_>,
    single: &Single<'_>,
    chosen: &mut NdArray<f64>,
) -> Result<f64, Error> {
    house.check()?;
    let slots = house.slots();
    let count = single.nodes.len();
    let actions = check_table(single.values, single.valid, single.extra, slots)?;
    let storages = house.storages();
    let storage = single.storage;
    let batteries = house.batteries;
    if storage >= storages
        || single.value_end.len() < count
        || chosen.shape().len() != 2
        || chosen.shape()[0] < slots
        || chosen.shape()[1] != 4
        || (!single.reserve_wh.is_empty() && single.reserve_wh.len() < slots)
    {
        return Err(undefined("the arrays of the storage do not fit the house"));
    }
    let is_vehicle = storage >= batteries;
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = vec![0.0; storages];
    let mut value = NdArray::try_filled(&[slots + 1, count], 0.0)?;
    let flagged = single.flag_target_wh > 0.0 && single.flag_last > 0;
    let reserved = !single.reserve_wh.is_empty();
    let mut open_value = NdArray::try_filled(&[slots + 1, count], 0.0)?;
    let penalty = single.penalty_per_wh;
    let flag_target = single.flag_target_wh;
    let flag_last = single.flag_last;
    let slots_int = i64::try_from(slots).expect("a count");
    for i in 0..count {
        value[[slots, i]] = single.value_end[i];
    }
    if flagged && flag_last >= slots_int {
        for i in 0..count {
            open_value[[slots, i]] =
                single.value_end[i] + positive(flag_target - single.nodes[i]) * penalty;
        }
    }
    let deadline_penalty = |value: &mut NdArray<f64>, slot: usize| -> Result<(), Error> {
        for i in 0..count {
            value[[slot, i]] += positive(single.penalty_target_wh - single.nodes[i]) * penalty;
            if single.vehicle_value.shape()[0] > 0 {
                value[[slot, i]] -= stored_energy_value(single.vehicle_value, single.nodes[i])?;
            }
        }
        Ok(())
    };
    for slot in (0..slots).rev() {
        // The deadline penalty and value apply to the state at the start of the deadline
        // slot.
        let only_idle = (1..actions).all(|action| single.valid[[slot, action]] == 0);
        if is_vehicle && only_idle {
            for i in 0..count {
                value[[slot, i]] = value[[slot + 1, i]];
            }
            if is_slot(slot, single.deadline) {
                deadline_penalty(&mut value, slot)?;
            }
            continue;
        }
        one.load_slot(slot, house);
        if flagged && is_slot(slot + 1, flag_last) && flag_last < slots_int {
            for i in 0..count {
                open_value[[slot + 1, i]] =
                    value[[slot + 1, i]] + positive(flag_target - single.nodes[i]) * penalty;
            }
        }
        let track = flagged && i64::try_from(slot).is_ok_and(|slot| slot < flag_last);
        for i in 0..count {
            let mut best = f64::INFINITY;
            let mut best_open = f64::INFINITY;
            for action in 0..actions {
                if single.valid[[slot, action]] == 0 {
                    continue;
                }
                let controls = action_of(single.values, slot, action);
                if !usable(
                    controls,
                    single.nodes[i],
                    single.low_wh,
                    single.high_wh,
                    is_vehicle,
                ) {
                    continue;
                }
                for (s, state) in soc.iter_mut().enumerate() {
                    *state = house.soc_path[[s, slot]];
                }
                soc[storage] = single.nodes[i];
                one.set_action(storage, batteries, controls);
                let cost = one.run_slot(
                    kern,
                    slot,
                    &mut soc,
                    batteries,
                    single.import_penalty_per_wh,
                )?;
                let next = row_of(&value, slot + 1);
                let total = cost
                    + single.extra[[slot, action]]
                    + interpolate(single.nodes, next, soc[storage], false)?;
                if total < best {
                    best = total;
                }
                if track {
                    let total_open = if soc[storage] >= flag_target - 1e-6 {
                        total
                    } else {
                        cost + single.extra[[slot, action]]
                            + interpolate(
                                single.nodes,
                                row_of(&open_value, slot + 1),
                                soc[storage],
                                false,
                            )?
                    };
                    if total_open < best_open {
                        best_open = total_open;
                    }
                }
            }
            value[[slot, i]] = best;
            if track {
                open_value[[slot, i]] = best_open;
            }
        }
        if reserved && single.reserve_wh[slot] > 0.0 {
            // The reserve applies to the state at the start of the slot, as the deadline
            // does.
            for i in 0..count {
                let missing =
                    positive(single.reserve_wh[slot] - single.nodes[i]) * single.reserve_per_wh;
                value[[slot, i]] += missing;
                if track {
                    open_value[[slot, i]] += missing;
                }
            }
        }
        if is_slot(slot, single.deadline) {
            deadline_penalty(&mut value, slot)?;
        }
    }

    // Forward pass from the true state: all actions are evaluated again at the actual state.
    let mut state = single.soc_start;
    let mut total_value = 0.0;
    let mut reached = !flagged || single.soc_start >= flag_target - 1e-6;
    for slot in 0..slots {
        one.load_slot(slot, house);
        let mut best = f64::INFINITY;
        let mut best_action = 0;
        let mut best_state = state;
        let mut best_cost = 0.0;
        let past_flag = i64::try_from(slot).is_ok_and(|slot| slot >= flag_last);
        for action in 0..actions {
            if single.valid[[slot, action]] == 0 {
                continue;
            }
            let controls = action_of(single.values, slot, action);
            if !usable(controls, state, single.low_wh, single.high_wh, is_vehicle) {
                continue;
            }
            for (s, value) in soc.iter_mut().enumerate() {
                *value = house.soc_path[[s, slot]];
            }
            soc[storage] = state;
            one.set_action(storage, batteries, controls);
            let mut cost = one.run_slot(
                kern,
                slot,
                &mut soc,
                batteries,
                single.import_penalty_per_wh,
            )?;
            cost += single.extra[[slot, action]];
            let table = if reached || past_flag || soc[storage] >= flag_target - 1e-6 {
                &value
            } else {
                &open_value
            };
            let total =
                cost + interpolate(single.nodes, row_of(table, slot + 1), soc[storage], false)?;
            if total < best {
                best = total;
                best_action = action;
                best_state = soc[storage];
                best_cost = cost;
            }
        }
        if actions > 0 {
            let controls = action_of(single.values, slot, best_action);
            for column in 0..4 {
                chosen[[slot, column]] = controls[column];
            }
        } else {
            return Err(undefined("an action table without actions"));
        }
        state = best_state;
        if state >= flag_target - 1e-6 {
            reached = true;
        }
        total_value += best_cost;
    }
    Ok(total_value)
}

/// The arguments of [`solve_pair`] beside the house (`storage_a` to `reserve_per_wh` of the
/// reference).
#[derive(Debug, Clone, Copy)]
pub struct Pair<'a> {
    /// Index of the first storage.
    pub storage_a: usize,
    /// Index of the second storage.
    pub storage_b: usize,
    /// State of charge of all storages after the last slot of the current plan \[Wh\].
    pub soc_final: &'a [f64],
    /// Action table of the first storage.
    pub values_a: &'a NdArray<f64>,
    /// Validity of its actions.
    pub valid_a: &'a NdArray<u8>,
    /// Cost of its actions not in the simulation.
    pub extra_a: &'a NdArray<f64>,
    /// Action table of the second storage.
    pub values_b: &'a NdArray<f64>,
    /// Validity of its actions.
    pub valid_b: &'a NdArray<u8>,
    /// Cost of its actions not in the simulation.
    pub extra_b: &'a NdArray<f64>,
    /// `(2, 6)` per storage: low \[Wh\], cell width \[Wh\], high \[Wh\], target \[Wh\],
    /// penalty per missing Wh \[EUR\], is-vehicle flag.
    pub geometry: &'a NdArray<f64>,
    /// Half width of the corridor in cells.
    pub corridor: i64,
    /// `(2,)` deadline slots of the two storages, -1 for none.
    pub deadlines: &'a [i64],
    /// `(2, segments, 3)` value of the energy of the two storages at their deadline.
    pub vehicle_values: &'a NdArray<f64>,
    /// Penalty of import above the limit \[EUR/Wh\].
    pub import_penalty_per_wh: f64,
    /// `(2, slots + 1)` reserve of the two storages per slot start \[Wh\]; `(2, 0)` for
    /// none.
    pub reserve_wh: &'a NdArray<f64>,
    /// `(2,)` penalty of a missing Wh of the reserve at one slot start.
    pub reserve_per_wh: &'a [f64],
}

/// The labels [`solve_pair`] writes, each `(slots + 1, labels)`: the results `label_cost`
/// to `back_action_b` of the reference.
#[derive(Debug, Clone, PartialEq)]
pub struct Labels {
    /// Cost of each label, inf where a label does not exist.
    pub cost: NdArray<f64>,
    /// State of the first storage per label \[Wh\].
    pub a: NdArray<f64>,
    /// State of the second storage per label \[Wh\].
    pub b: NdArray<f64>,
    /// Index of the label before.
    pub back_label: NdArray<i64>,
    /// Action index of the first storage that led to the label.
    pub back_action_a: NdArray<i64>,
    /// Action index of the second storage.
    pub back_action_b: NdArray<i64>,
}

/// Returns `int((state - low) / width + 0.5)` of compiled code: the cell of a state.
fn cell(state: f64, low: f64, width: f64) -> Result<i64, Error> {
    Ok(njit::int(njit::true_div(state - low, width)? + 0.5))
}

/// Searches the joint plan of two storages with labels in a corridor of state cells.
///
/// Port of `dpkernel.py:solve_pair`. The state of a label is the exact pair of states of
/// charge; a cell of the grid keeps the cheapest label (the first of equal costs).
///
/// # Errors
///
/// What [`run_plan`] and [`stored_energy_value`] return; `ZeroDivisionError` for a cell
/// width of 0; [`eos_models::Error::Undefined`] for arrays that do not fit each other.
pub fn solve_pair(
    kern: &Kern<'_>,
    house: &House<'_>,
    pair: &Pair<'_>,
    labels: &mut Labels,
) -> Result<(), Error> {
    house.check()?;
    let slots = house.slots();
    let storages = house.storages();
    let batteries = house.batteries;
    let actions_a = check_table(pair.values_a, pair.valid_a, pair.extra_a, slots)?;
    let actions_b = check_table(pair.values_b, pair.valid_b, pair.extra_b, slots)?;
    // int64 of compiled code, which wraps.
    let side = pair.corridor.wrapping_mul(2).wrapping_add(1);
    let corridor = usize::try_from(pair.corridor).ok();
    let width = usize::try_from(side).ok();
    let count = usize::try_from(side.wrapping_mul(side)).ok();
    let shaped = |shape: &[usize]| shape.len() == 2 && shape[0] > slots && Some(shape[1]) == count;
    let reserve = pair.reserve_wh.shape();
    let values = pair.vehicle_values.shape();
    let fits = pair.storage_a < storages
        && pair.storage_b < storages
        && pair.soc_final.len() >= storages
        && pair.geometry.shape() == [2, 6]
        && pair.deadlines.len() >= 2
        && values.len() == 3
        && values[0] == 2
        && values[2] == 3
        && reserve.len() == 2
        && reserve[0] == 2
        && (reserve[1] == 0 || reserve[1] >= slots)
        && pair.reserve_per_wh.len() >= 2
        && shaped(labels.cost.shape())
        && shaped(labels.a.shape())
        && shaped(labels.b.shape())
        && shaped(labels.back_label.shape())
        && shaped(labels.back_action_a.shape())
        && shaped(labels.back_action_b.shape());
    let (Some(corridor), Some(width), Some(count), true) = (corridor, width, count, fits) else {
        return Err(undefined("the arrays of the pair do not fit the house"));
    };
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = vec![0.0; storages];
    let geometry = |storage: usize, column: usize| pair.geometry[[storage, column]];
    let vehicle_a = geometry(0, 5) != 0.0;
    let vehicle_b = geometry(1, 5) != 0.0;
    let plane = |index: usize| -> Result<NdArray<f64>, Error> {
        let size = values[1] * 3;
        let memory = &pair.vehicle_values.as_slice()[index * size..(index + 1) * size];
        Ok(NdArray::from_vec(&[values[1], 3], memory.to_vec()).expect("the plane of the array"))
    };
    let segments = [plane(0)?, plane(1)?];
    for slot in 0..=slots {
        for label in 0..count {
            labels.cost[[slot, label]] = f64::INFINITY;
        }
    }
    let center = corridor * width + corridor;
    labels.cost[[0, center]] = 0.0;
    labels.a[[0, center]] = house.soc_path[[pair.storage_a, 0]];
    labels.b[[0, center]] = house.soc_path[[pair.storage_b, 0]];
    let corridor = pair.corridor;
    for slot in 0..slots {
        one.load_slot(slot, house);
        // Cells of the next slot's current trajectory.
        let (next_a, next_b) = if slot + 1 < slots {
            (
                house.soc_path[[pair.storage_a, slot + 1]],
                house.soc_path[[pair.storage_b, slot + 1]],
            )
        } else {
            (
                pair.soc_final[pair.storage_a],
                pair.soc_final[pair.storage_b],
            )
        };
        for label in 0..count {
            let mut base_cost = labels.cost[[slot, label]];
            if base_cost.is_infinite() {
                continue;
            }
            let state_a = labels.a[[slot, label]];
            let state_b = labels.b[[slot, label]];
            if is_slot(slot, pair.deadlines[0]) {
                base_cost += positive(geometry(0, 3) - state_a) * geometry(0, 4);
                if values[1] > 0 {
                    base_cost -= stored_energy_value(&segments[0], state_a)?;
                }
            }
            if is_slot(slot, pair.deadlines[1]) {
                base_cost += positive(geometry(1, 3) - state_b) * geometry(1, 4);
                if values[1] > 0 {
                    base_cost -= stored_energy_value(&segments[1], state_b)?;
                }
            }
            if reserve[1] > 0 {
                base_cost +=
                    positive(pair.reserve_wh[[0, slot]] - state_a) * pair.reserve_per_wh[0];
                base_cost +=
                    positive(pair.reserve_wh[[1, slot]] - state_b) * pair.reserve_per_wh[1];
            }
            for action_a in 0..actions_a {
                let controls_a = action_of(pair.values_a, slot, action_a);
                if pair.valid_a[[slot, action_a]] == 0
                    || !usable(
                        controls_a,
                        state_a,
                        geometry(0, 0),
                        geometry(0, 2),
                        vehicle_a,
                    )
                {
                    continue;
                }
                for action_b in 0..actions_b {
                    let controls_b = action_of(pair.values_b, slot, action_b);
                    if pair.valid_b[[slot, action_b]] == 0
                        || !usable(
                            controls_b,
                            state_b,
                            geometry(1, 0),
                            geometry(1, 2),
                            vehicle_b,
                        )
                    {
                        continue;
                    }
                    for (s, value) in soc.iter_mut().enumerate() {
                        *value = house.soc_path[[s, slot]];
                    }
                    soc[pair.storage_a] = state_a;
                    soc[pair.storage_b] = state_b;
                    one.set_action(pair.storage_a, batteries, controls_a);
                    one.set_action(pair.storage_b, batteries, controls_b);
                    let mut cost =
                        one.run_slot(kern, slot, &mut soc, batteries, pair.import_penalty_per_wh)?;
                    cost +=
                        base_cost + pair.extra_a[[slot, action_a]] + pair.extra_b[[slot, action_b]];
                    let new_a = soc[pair.storage_a];
                    let new_b = soc[pair.storage_b];
                    let cell_a = cell(new_a, geometry(0, 0), geometry(0, 1))?;
                    let cell_b = cell(new_b, geometry(1, 0), geometry(1, 1))?;
                    let center_a = cell(next_a, geometry(0, 0), geometry(0, 1))?;
                    let center_b = cell(next_b, geometry(1, 0), geometry(1, 1))?;
                    let row = cell_a.wrapping_sub(center_a).wrapping_add(corridor);
                    let column = cell_b.wrapping_sub(center_b).wrapping_add(corridor);
                    if row < 0 || row >= side || column < 0 || column >= side {
                        continue;
                    }
                    let target = usize::try_from(row * side + column).expect("inside");
                    if cost < labels.cost[[slot + 1, target]] {
                        labels.cost[[slot + 1, target]] = cost;
                        labels.a[[slot + 1, target]] = new_a;
                        labels.b[[slot + 1, target]] = new_b;
                        labels.back_label[[slot + 1, target]] =
                            i64::try_from(label).expect("a label");
                        labels.back_action_a[[slot + 1, target]] =
                            i64::try_from(action_a).expect("an action");
                        labels.back_action_b[[slot + 1, target]] =
                            i64::try_from(action_b).expect("an action");
                    }
                }
            }
        }
    }
    Ok(())
}

/// Returns `abs(a - b) > 1e-9`: false for NaN.
fn differs(a: f64, b: f64) -> bool {
    (a - b).abs() > 1e-9
}

/// The heat levels and the electricity of one thermal device for
/// [`thermal_cost_curve`] (`data` to `current_wh` of the reference).
#[derive(Debug, Clone, Copy)]
pub struct HeatLevels<'a> {
    /// The arrays of the device.
    pub data: &'a ThermalArrays<'a>,
    /// `(slots, levels)` heat levels of every slot \[W\], ascending.
    pub levels: &'a NdArray<f64>,
    /// `(slots,)` number of levels of every slot.
    pub counts: &'a [i64],
    /// Penalty of import above the limit \[EUR/Wh\].
    pub import_penalty_per_wh: f64,
    /// Electricity of the heat pump per slot in the current plan \[Wh\].
    pub current_wh: &'a [f64],
}

/// Returns the exact cost of every (slot, heat level, ramp) with the consequences followed
/// \[EUR\], and writes the state of charge after the horizon into `final_soc`.
///
/// Port of `dpkernel.py:thermal_cost_curve`. `final_soc` is `(slots, levels, 2,
/// storages)`; the entries not computed keep their value (inf in the curve).
///
/// # Errors
///
/// What [`run_plan`] and [`thermal_electric_wh`] return; [`eos_models::Error::Undefined`]
/// for arrays that do not fit each other.
pub fn thermal_cost_curve(
    kern: &Kern<'_>,
    house: &House<'_>,
    heat: &HeatLevels<'_>,
    final_soc: &mut NdArray<f64>,
) -> Result<NdArray<f64>, Error> {
    house.check()?;
    let slots = house.slots();
    let storages = house.storages();
    let batteries = house.batteries;
    let shape = heat.levels.shape();
    let width = if shape.len() == 2 { shape[1] } else { 0 };
    let fits = shape.len() == 2
        && shape[0] >= slots
        && heat.counts.len() >= slots
        && heat.counts[..slots]
            .iter()
            .all(|&count| usize::try_from(count).map_or(true, |count| count <= width))
        && heat.current_wh.len() >= slots
        && final_soc.shape().len() == 4
        && final_soc.shape()[0] >= slots
        && final_soc.shape()[1] >= width
        && final_soc.shape()[2] == 2
        && final_soc.shape()[3] == storages;
    if !fits {
        return Err(undefined("the heat levels do not fit the house"));
    }
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = vec![0.0; storages];
    let mut curve = NdArray::try_filled(&[slots, width, 2], f64::INFINITY)?;
    let penalty = heat.import_penalty_per_wh;
    // The current plan: cost of each slot and the states after it.
    let mut base_cost = vec![0.0; slots];
    let mut after = NdArray::try_filled(&[slots, storages], 0.0)?;
    for (storage, value) in soc.iter_mut().enumerate() {
        *value = house.soc_path[[storage, 0]];
    }
    for slot in 0..slots {
        one.load_slot(slot, house);
        base_cost[slot] = one.run_slot(kern, slot, &mut soc, batteries, penalty)?;
        for (storage, &value) in soc.iter().enumerate() {
            after[[slot, storage]] = value;
        }
    }
    let mut base_tail = vec![0.0; slots + 1];
    for slot in (0..slots).rev() {
        base_tail[slot] = base_tail[slot + 1] + base_cost[slot];
    }
    for slot in 0..slots {
        // range() of a negative count is empty.
        let count = usize::try_from(heat.counts[slot]).unwrap_or(0);
        for level in 0..count {
            let heat_w = heat.levels[[slot, level]];
            for ramp in 0..2 {
                if ramp == 1 && level + 1 < count {
                    continue; // only the top level needs the start (its price per unit of ramp)
                }
                let previous = if ramp == 1 { 0.0 } else { 1.0 };
                let (energy, _) = thermal_electric_wh(heat.data, slot, heat_w, previous)?;
                for (storage, value) in soc.iter_mut().enumerate() {
                    *value = house.soc_path[[storage, slot]];
                }
                one.load_slot(slot, house);
                one.load[0] = house.load[slot] - heat.current_wh[slot] + energy;
                let mut total = one.run_slot(kern, slot, &mut soc, batteries, penalty)?;
                let mut follow = slot + 1;
                while follow < slots {
                    let same = (0..storages)
                        .all(|storage| !differs(soc[storage], after[[follow - 1, storage]]));
                    if same {
                        break;
                    }
                    one.load_slot(follow, house);
                    total += one.run_slot(kern, follow, &mut soc, batteries, penalty)?;
                    follow += 1;
                }
                if follow < slots {
                    total += base_tail[follow];
                    for (storage, value) in soc.iter_mut().enumerate() {
                        *value = after[[slots - 1, storage]];
                    }
                }
                curve[[slot, level, ramp]] = total;
                for (storage, &value) in soc.iter().enumerate() {
                    final_soc[[slot, level, ramp, storage]] = value;
                }
            }
        }
    }
    Ok(curve)
}
