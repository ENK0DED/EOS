//! Compiled planning of one storage or of a pair of storages against the rest of the house.
//!
//! Port of `akkudoktoreos/optimization/search/dpkernel.py`, compiled code of the reference
//! (`@njit`). The slot physics is the kernel's own ([`eos_kernel::core::run_plan`] on a
//! one-slot problem): in each slot the other devices keep their planned controls and their
//! states of charge of the current plan, only the planned storages vary.
//!
//! The compiled reference does not check an index. Before a planner runs, the port checks
//! the number of dimensions of each array as numba does when it compiles the planner
//! (`TypingError`). Then it reads and writes every array as compiled code does
//! ([`eos_numeric::unchecked`]): a position outside its axis reaches the element at the
//! same flat offset, and only an access outside the memory of an array returns
//! [`eos_models::Error::Undefined`], see `rust/PORTING.md`.

use eos_kernel::core::{
    KernelInputs, N_DEVICE, N_SERIES, N_TOTALS, PlanArrays, TO_BALANCE, TO_IMPORT_EXCESS,
    check_inputs, run_plan,
};
use eos_kernel::problem::KernelArrays;
use eos_models::error::truth_element;
use eos_models::thermal::{ThermalArrays, thermal_electric_wh};
use eos_numeric::unchecked::{Leading, LeadingMut, Unchecked, UncheckedMut};
use eos_numeric::{NdArray, View2, njit, py};
use eos_objective::objective::stored_energy_value_in;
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

/// The arrays of a [`House`] as compiled code reads them.
#[derive(Debug, Clone, Copy)]
struct HouseViews<'a> {
    pv: Unchecked<'a, f64, 1>,
    load: Unchecked<'a, f64, 1>,
    price: Unchecked<'a, f64, 1>,
    tariff: Unchecked<'a, f64, 1>,
    available: Unchecked<'a, f64, 2>,
    soc_path: Unchecked<'a, f64, 2>,
    plan_grid: Unchecked<'a, f64, 2>,
    plan_discharge: Unchecked<'a, f64, 2>,
    plan_pv: Unchecked<'a, f64, 2>,
    plan_export: Unchecked<'a, f64, 2>,
    plan_vehicle: Unchecked<'a, f64, 2>,
}

impl HouseViews<'_> {
    /// Returns `pv.shape[0]`.
    fn slots(&self) -> usize {
        self.pv.shape()[0]
    }

    /// Returns `soc_path.shape[0]`.
    fn storages(&self) -> usize {
        self.soc_path.shape()[0]
    }
}

impl<'a> House<'a> {
    /// Returns the views of the arrays.
    ///
    /// # Errors
    ///
    /// `TypingError` for an array of another number of dimensions than two (the plug-in
    /// states, the states of charge and the plans), as numba refuses it before the
    /// function runs.
    fn views(&self) -> Result<HouseViews<'a>, Error> {
        Ok(HouseViews {
            pv: Unchecked::slice("pv", self.pv),
            load: Unchecked::slice("load", self.load),
            price: Unchecked::slice("price", self.price),
            tariff: Unchecked::slice("tariff", self.tariff),
            available: Unchecked::of("available", self.available)?,
            soc_path: Unchecked::of("soc_path", self.soc_path)?,
            plan_grid: Unchecked::of("plan_grid", self.plan_grid)?,
            plan_discharge: Unchecked::of("plan_discharge", self.plan_discharge)?,
            plan_pv: Unchecked::of("plan_pv", self.plan_pv)?,
            plan_export: Unchecked::of("plan_export", self.plan_export)?,
            plan_vehicle: Unchecked::of("plan_vehicle", self.plan_vehicle)?,
        })
    }
}

/// Checks the dimensions of the kernel arrays as numba does when it compiles a planner
/// (with `run_plan` nested in it): before the planner runs. Returns the view of the
/// floors (`K_S_FLOOR`).
///
/// # Errors
///
/// `TypingError` for an array of another number of dimensions
/// ([`eos_kernel::core::check_inputs`], and two for the floors).
fn check_kern<'a>(kern: &Kern<'a>) -> Result<Unchecked<'a, f64, 2>, Error> {
    let floors = Unchecked::of("kern[K_S_FLOOR]", &kern.data.storage_floor)?;
    // The arrays of the one-slot problem have the dimensions of the reference.
    let one = OneSlot::new(0, 0)?;
    check_inputs(&one.inputs(kern, &kern.data.constants, 0))?;
    Ok(floors)
}

/// Returns `valid[slot, action] != 0` as the condition of an `if` in compiled code.
///
/// Of a validity table of two dimensions the part is one number. Of one with more it is
/// an array, and numba takes the truth value of the comparison (measured on numba 0.68.1
/// with a third axis of 0, 1 and 2 elements).
///
/// # Errors
///
/// The `ValueError` of numpy for the truth value of an array without elements or with
/// several; [`eos_models::Error::Undefined`] for a part outside the memory of the table.
fn is_valid(valid: &Leading<'_, u8, 2>, slot: usize, action: usize) -> Result<bool, Error> {
    Ok(truth_element(valid.part((slot, action))?)? != 0)
}

/// Entry of the validity table of an action the device must take, e.g. the held full
/// charge: it is never skipped as useless, also where it changes nothing (grid charging of
/// a full battery). `dpkernel.py:MANDATORY`.
pub const MANDATORY: u8 = 2;

/// Returns `valid[slot, action] != MANDATORY` as a condition of compiled code, after
/// [`is_valid`] held for the same part.
///
/// # Errors
///
/// As [`is_valid`].
fn is_optional(valid: &Leading<'_, u8, 2>, slot: usize, action: usize) -> Result<bool, Error> {
    Ok(truth_element(valid.part((slot, action))?)? != MANDATORY)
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

    /// Returns the inputs of `run_plan` of the one-slot problem.
    fn inputs<'s>(
        &'s self,
        kern: &Kern<'s>,
        constants: &'s [f64],
        batteries: usize,
    ) -> KernelInputs<'s> {
        let data = kern.data;
        KernelInputs {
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
        }
    }

    /// Copies the data and the planned controls of `slot` into the one-slot arrays.
    ///
    /// Port of `dpkernel.py:_load_slot`.
    fn load_slot(&mut self, slot: usize, house: &HouseViews<'_>) -> Result<(), Error> {
        self.pv[0] = house.pv.get(slot)?;
        self.load[0] = house.load.get(slot)?;
        self.price[0] = house.price.get(slot)?;
        self.tariff[0] = house.tariff.get(slot)?;
        let mut available = UncheckedMut::<f64, 2>::of("one[O_AVAILABLE]", &mut self.available)?;
        for storage in 0..house.available.shape()[0] {
            available.set((storage, 0_usize), house.available.get((storage, slot))?)?;
        }
        let mut grid = UncheckedMut::<f64, 2>::of("one[O_GRID]", &mut self.grid)?;
        let mut discharge = UncheckedMut::<f64, 2>::of("one[O_DISCHARGE]", &mut self.discharge)?;
        let mut pv_charge = UncheckedMut::<f64, 2>::of("one[O_PV_CHARGE]", &mut self.pv_charge)?;
        let mut export = UncheckedMut::<f64, 2>::of("one[O_EXPORT]", &mut self.export)?;
        for battery in 0..house.plan_grid.shape()[0] {
            grid.set((battery, 0_usize), house.plan_grid.get((battery, slot))?)?;
            discharge.set(
                (battery, 0_usize),
                house.plan_discharge.get((battery, slot))?,
            )?;
            pv_charge.set((battery, 0_usize), house.plan_pv.get((battery, slot))?)?;
            export.set((battery, 0_usize), house.plan_export.get((battery, slot))?)?;
        }
        let mut vehicle = UncheckedMut::<f64, 2>::of("one[O_VEHICLE]", &mut self.vehicle)?;
        for index in 0..house.plan_vehicle.shape()[0] {
            vehicle.set((index, 0_usize), house.plan_vehicle.get((index, slot))?)?;
        }
        Ok(())
    }

    /// Puts the controls of an action into the one-slot arrays for `storage`.
    ///
    /// Port of `dpkernel.py:_set_action`.
    fn set_action(
        &mut self,
        storage: usize,
        batteries: usize,
        action: Unchecked<'_, f64, 1>,
    ) -> Result<(), Error> {
        if storage < batteries {
            let row = (storage, 0_usize);
            UncheckedMut::<f64, 2>::of("one[O_GRID]", &mut self.grid)?
                .set(row, action.get(0_usize)?)?;
            UncheckedMut::<f64, 2>::of("one[O_DISCHARGE]", &mut self.discharge)?
                .set(row, action.get(1_usize)?)?;
            UncheckedMut::<f64, 2>::of("one[O_PV_CHARGE]", &mut self.pv_charge)?
                .set(row, action.get(2_usize)?)?;
            UncheckedMut::<f64, 2>::of("one[O_EXPORT]", &mut self.export)?
                .set(row, action.get(3_usize)?)?;
        } else {
            UncheckedMut::<f64, 2>::of("one[O_VEHICLE]", &mut self.vehicle)?
                .set((storage - batteries, 0_usize), action.get(0_usize)?)?;
        }
        Ok(())
    }

    /// Simulates one slot; returns its balance plus the penalty of the import above the
    /// limit.
    ///
    /// Port of `dpkernel.py:_run_slot`. `floors` is `kern[K_S_FLOOR]`.
    fn run_slot(
        &mut self,
        kern: &Kern<'_>,
        floors: &Unchecked<'_, f64, 2>,
        slot: usize,
        soc: &mut [f64],
        batteries: usize,
        import_penalty_per_wh: f64,
    ) -> Result<f64, Error> {
        let mut floor = UncheckedMut::<f64, 2>::of("one[O_FLOOR]", &mut self.floor)?;
        for storage in 0..floors.shape()[0] {
            floor.set((storage, 0_usize), floors.get((storage, slot))?)?;
        }
        let constants = if slot == 0 {
            &kern.data.constants
        } else {
            &kern.constants_rest
        };
        let inputs = KernelInputs {
            constants,
            pv: &self.pv,
            load: &self.load,
            price: &self.price,
            tariff: &self.tariff,
            load_axis: kern.data.load_axis,
            load_levels: kern.data.load_levels,
            load_values: kern.data.load_values,
            s_fields: &kern.data.storage_fields,
            s_tables: &kern.data.storage_tables,
            s_rates: &kern.data.storage_rates,
            s_available: &self.available,
            s_floor: &self.floor,
            batteries,
            i_fields: &kern.data.inverter_fields,
            curve_x: &kern.data.curve_x,
            curve_y: &kern.data.curve_y,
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
/// Port of `dpkernel.py:_usable`. `action` is `values[slot, action]` of an action table,
/// read without a check: an action of fewer than four controls reads on into the next.
///
/// # Errors
///
/// [`eos_models::Error::Undefined`] for a control read outside the memory of the table
/// (only the controls the condition needs are read).
pub fn usable(
    action: Unchecked<'_, f64, 1>,
    state: f64,
    low_wh: f64,
    high_wh: f64,
    is_vehicle: bool,
) -> Result<bool, Error> {
    if is_vehicle {
        return Ok(action.get(0_usize)? <= 0.0 || state < high_wh - 1e-6);
    }
    if state >= high_wh - 1e-6 && action.get(0_usize)? > 0.0 {
        return Ok(false);
    }
    if state <= low_wh + 1e-6 && (action.get(1_usize)? > 0.0 || action.get(3_usize)? > 0.0) {
        // An empty battery cannot discharge, but the PV charge ceiling of the action still
        // counts.
        return Ok(action.get(2_usize)? < 1.0 && action.get(3_usize)? <= 0.0);
    }
    Ok(true)
}

/// Returns `soc[index]` of compiled code on the local states of charge: a storage index
/// beyond the storages reaches the element at the wrapped address, as [`set_soc`] writes
/// it.
fn get_soc(soc: &[f64], index: usize) -> Result<f64, Error> {
    Ok(Unchecked::slice("soc", soc).get(index)?)
}

/// Returns `soc[index] = value` of compiled code on the local states of charge.
fn set_soc(soc: &mut [f64], index: usize, value: f64) -> Result<(), Error> {
    Ok(UncheckedMut::slice("soc", soc).set(index, value)?)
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
    /// Validity of the actions `(slots, actions)`: 0 not allowed, 1 tried where it can
    /// change something, [`MANDATORY`] always tried.
    pub valid: &'a NdArray<u8>,
    /// Cost of the actions not in the simulation `(slots, actions)`.
    pub extra: &'a NdArray<f64>,
    /// Lowest usable state of charge \[Wh\].
    pub low_wh: f64,
    /// State of charge from which on the storage is not charged \[Wh\].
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

/// Returns a row of a local array of two dimensions (the rows of the reference are in its
/// shape).
fn row_of(values: &NdArray<f64>, row: usize) -> &[f64] {
    let width = values.shape()[1];
    &values.as_slice()[row * width..(row + 1) * width]
}

/// Returns `py::max(x, 0.0)`.
fn positive(x: f64) -> f64 {
    py::max(x, 0.0)
}

/// Returns whether a slot index equals a deadline of the reference (an int).
fn is_slot(slot: usize, deadline: i64) -> bool {
    i64::try_from(slot).is_ok_and(|slot| slot == deadline)
}

/// Returns `np.zeros(length)` of compiled code.
fn zeros(length: usize) -> Result<Vec<f64>, Error> {
    Ok(NdArray::try_filled_compiled(&[length], 0.0)?.into_vec())
}

/// Plans one storage; writes the chosen action per slot into `chosen` and returns its
/// value; `inf` if a slot has no admissible action (`chosen` is then incomplete).
///
/// Port of `dpkernel.py:solve_single`: a backward dynamic programme over the nodes, with
/// the extra layer "full charge not yet reached" up to `flag_last`, then a forward pass from
/// the true state that evaluates all actions again. `chosen` is `(slots, 4)`: a further
/// axis takes each value along it, and columns beyond the fourth keep theirs.
///
/// # Errors
///
/// `TypingError` before the planner runs for an array of other dimensions than the
/// reference is compiled for (the validity and `chosen` may have more); the `ValueError` of
/// numba for more batteries than storages and of numpy for the truth value of a validity
/// part of several or no elements; what [`run_plan`], [`interpolate`] and
/// [`stored_energy_value_in`] return; [`eos_models::Error::Undefined`] where the reference
/// reads or writes outside an array.
pub fn solve_single(
    kern: &Kern<'_>,
    house: &House<'_>,
    single: &Single<'_>,
    chosen: &mut NdArray<f64>,
) -> Result<f64, Error> {
    let arrays = house.views()?;
    let values = Unchecked::<f64, 3>::of("values", single.values)?;
    let valid = Leading::<u8, 2>::of("valid", single.valid)?;
    let extra = Unchecked::<f64, 2>::of("extra", single.extra)?;
    let vehicle_value = Unchecked::<f64, 2>::of("vehicle_value", single.vehicle_value)?;
    let mut chosen = LeadingMut::<f64, 2>::of("chosen", chosen)?;
    let floors = check_kern(kern)?;
    let nodes = single.nodes;
    let value_end = Unchecked::slice("value_end", single.value_end);
    let reserve_wh = Unchecked::slice("reserve_wh", single.reserve_wh);
    let slots = arrays.slots();
    let count = nodes.len();
    let actions = values.shape()[1];
    let storages = arrays.storages();
    let storage = single.storage;
    let batteries = house.batteries;
    let is_vehicle = storage >= batteries;
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = zeros(storages)?;
    let mut value = NdArray::try_filled_compiled(&[slots + 1, count], 0.0)?;
    let flagged = single.flag_target_wh > 0.0 && single.flag_last > 0;
    let reserved = !single.reserve_wh.is_empty();
    let mut open_value = NdArray::try_filled_compiled(&[slots + 1, count], 0.0)?;
    let penalty = single.penalty_per_wh;
    let flag_target = single.flag_target_wh;
    let flag_last = single.flag_last;
    // The length of an array fits an int64.
    let slots_int = i64::try_from(slots).unwrap_or(i64::MAX);
    let before_flag = |slot: usize| i64::try_from(slot).is_ok_and(|slot| slot < flag_last);
    for i in 0..count {
        value[[slots, i]] = value_end.get(i)?;
    }
    if flagged && flag_last >= slots_int {
        for i in 0..count {
            open_value[[slots, i]] = value_end.get(i)? + positive(flag_target - nodes[i]) * penalty;
        }
    }
    let deadline_penalty = |value: &mut NdArray<f64>, slot: usize| -> Result<(), Error> {
        for i in 0..count {
            value[[slot, i]] += positive(single.penalty_target_wh - nodes[i]) * penalty;
            if vehicle_value.shape()[0] > 0 {
                value[[slot, i]] -= stored_energy_value_in(vehicle_value, nodes[i])?;
            }
        }
        Ok(())
    };
    for slot in (0..slots).rev() {
        // The deadline penalty and value apply to the state at the start of the deadline
        // slot.
        let mut only_idle = true;
        for action in 1..actions {
            if is_valid(&valid, slot, action)? {
                only_idle = false;
                break;
            }
        }
        if is_vehicle && only_idle {
            for i in 0..count {
                value[[slot, i]] = value[[slot + 1, i]];
            }
            if is_slot(slot, single.deadline) {
                deadline_penalty(&mut value, slot)?;
            }
            continue;
        }
        one.load_slot(slot, &arrays)?;
        if flagged && is_slot(slot + 1, flag_last) && flag_last < slots_int {
            for i in 0..count {
                open_value[[slot + 1, i]] =
                    value[[slot + 1, i]] + positive(flag_target - nodes[i]) * penalty;
            }
        }
        let track = flagged && before_flag(slot);
        for i in 0..count {
            let mut best = f64::INFINITY;
            let mut best_open = f64::INFINITY;
            for action in 0..actions {
                if !is_valid(&valid, slot, action)? {
                    continue;
                }
                let controls = values.sub(slot).sub(action);
                if is_optional(&valid, slot, action)?
                    && !usable(
                        controls,
                        nodes[i],
                        single.low_wh,
                        single.high_wh,
                        is_vehicle,
                    )?
                {
                    continue;
                }
                for (s, state) in soc.iter_mut().enumerate() {
                    *state = arrays.soc_path.get((s, slot))?;
                }
                set_soc(&mut soc, storage, nodes[i])?;
                one.set_action(storage, batteries, controls)?;
                let cost = one.run_slot(
                    kern,
                    &floors,
                    slot,
                    &mut soc,
                    batteries,
                    single.import_penalty_per_wh,
                )?;
                let total = cost
                    + extra.get((slot, action))?
                    + interpolate(
                        nodes,
                        row_of(&value, slot + 1),
                        get_soc(&soc, storage)?,
                        false,
                    )?;
                if total < best {
                    best = total;
                }
                if track {
                    let total_open = if get_soc(&soc, storage)? >= flag_target - 1e-6 {
                        total
                    } else {
                        cost + extra.get((slot, action))?
                            + interpolate(
                                nodes,
                                row_of(&open_value, slot + 1),
                                get_soc(&soc, storage)?,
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
        if reserved && reserve_wh.get(slot)? > 0.0 {
            // The reserve applies to the state at the start of the slot, as the deadline
            // does.
            for i in 0..count {
                let missing = positive(reserve_wh.get(slot)? - nodes[i]) * single.reserve_per_wh;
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
        one.load_slot(slot, &arrays)?;
        let mut best = f64::INFINITY;
        let mut best_action: Option<usize> = None;
        let mut best_state = state;
        let mut best_cost = 0.0;
        let past_flag = !before_flag(slot);
        for action in 0..actions {
            if !is_valid(&valid, slot, action)? {
                continue;
            }
            let controls = values.sub(slot).sub(action);
            if is_optional(&valid, slot, action)?
                && !usable(controls, state, single.low_wh, single.high_wh, is_vehicle)?
            {
                continue;
            }
            for (s, state) in soc.iter_mut().enumerate() {
                *state = arrays.soc_path.get((s, slot))?;
            }
            set_soc(&mut soc, storage, state)?;
            one.set_action(storage, batteries, controls)?;
            let mut cost = one.run_slot(
                kern,
                &floors,
                slot,
                &mut soc,
                batteries,
                single.import_penalty_per_wh,
            )?;
            cost += extra.get((slot, action))?;
            let table = if reached || past_flag || get_soc(&soc, storage)? >= flag_target - 1e-6 {
                &value
            } else {
                &open_value
            };
            let total = cost
                + interpolate(
                    nodes,
                    row_of(table, slot + 1),
                    get_soc(&soc, storage)?,
                    false,
                )?;
            if total < best {
                best = total;
                best_action = Some(action);
                best_state = get_soc(&soc, storage)?;
                best_cost = cost;
            }
        }
        let Some(best_action) = best_action else {
            return Ok(f64::INFINITY);
        };
        for column in 0..4_usize {
            chosen.fill((slot, column), values.get((slot, best_action, column))?)?;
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
    /// `(2, 6)` per storage: low \[Wh\], cell width \[Wh\], full \[Wh\], target \[Wh\],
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

/// Returns how many labels the compiled loops `for label in range(width * width)` of
/// `solve_pair` run for the int64 square `count` of the width.
///
/// The square of an odd width is odd, so it wraps to a negative number or stays positive.
/// For a negative one both loops still run their first label (measured on numba 0.68.1
/// for corridors 2^61 and 3 * 2^60: `label_cost[1:, 0]` is set to infinity, and a cell
/// width of 0 raises the `ZeroDivisionError` of the first label).
fn label_trips(count: i64) -> i64 {
    if count < 1 { 1 } else { count }
}

/// Returns an action index as the int64 compiled code stores (an index of an array).
fn int64(index: usize) -> i64 {
    i64::try_from(index).unwrap_or(i64::MAX)
}

/// Searches the joint plan of two storages with labels in a corridor of state cells.
///
/// Port of `dpkernel.py:solve_pair`. The state of a label is the exact pair of states of
/// charge; a cell of the grid keeps the cheapest label (the first of equal costs). The
/// width `2 * corridor + 1` and the label count are int64 arithmetic that wraps, as in
/// compiled code; the label arrays are read and written without a check, and the three
/// arrays of indices take each value along further axes.
///
/// # Errors
///
/// `TypingError` before the planner runs for an array of other dimensions than the
/// reference is compiled for (the validities and the arrays of indices may have more); the
/// `ValueError` of numba for more batteries than storages and of numpy for the truth value
/// of a validity part of several or no elements; what [`run_plan`] and
/// [`stored_energy_value_in`] return; `ZeroDivisionError` for a cell width of 0;
/// [`eos_models::Error::Undefined`] where the reference reads or writes outside an array.
pub fn solve_pair(
    kern: &Kern<'_>,
    house: &House<'_>,
    pair: &Pair<'_>,
    labels: &mut Labels,
) -> Result<(), Error> {
    let arrays = house.views()?;
    let values_a = Unchecked::<f64, 3>::of("values_a", pair.values_a)?;
    let valid_a = Leading::<u8, 2>::of("valid_a", pair.valid_a)?;
    let extra_a = Unchecked::<f64, 2>::of("extra_a", pair.extra_a)?;
    let values_b = Unchecked::<f64, 3>::of("values_b", pair.values_b)?;
    let valid_b = Leading::<u8, 2>::of("valid_b", pair.valid_b)?;
    let extra_b = Unchecked::<f64, 2>::of("extra_b", pair.extra_b)?;
    let geometry = Unchecked::<f64, 2>::of("geometry", pair.geometry)?;
    let vehicle_values = Unchecked::<f64, 3>::of("vehicle_values", pair.vehicle_values)?;
    let reserve_wh = Unchecked::<f64, 2>::of("reserve_wh", pair.reserve_wh)?;
    let Labels {
        cost: label_cost,
        a: label_a,
        b: label_b,
        back_label,
        back_action_a,
        back_action_b,
    } = labels;
    let mut label_cost = UncheckedMut::<f64, 2>::of("label_cost", label_cost)?;
    let mut label_a = UncheckedMut::<f64, 2>::of("label_a", label_a)?;
    let mut label_b = UncheckedMut::<f64, 2>::of("label_b", label_b)?;
    let mut back_label = LeadingMut::<i64, 2>::of("back_label", back_label)?;
    let mut back_action_a = LeadingMut::<i64, 2>::of("back_action_a", back_action_a)?;
    let mut back_action_b = LeadingMut::<i64, 2>::of("back_action_b", back_action_b)?;
    let floors = check_kern(kern)?;
    let soc_final = Unchecked::slice("soc_final", pair.soc_final);
    let deadlines = Unchecked::slice("deadlines", pair.deadlines);
    let reserve_per_wh = Unchecked::slice("reserve_per_wh", pair.reserve_per_wh);
    let (storage_a, storage_b) = (pair.storage_a, pair.storage_b);
    let slots = arrays.slots();
    let storages = arrays.storages();
    let batteries = house.batteries;
    let corridor = pair.corridor;
    let width = corridor.wrapping_mul(2).wrapping_add(1);
    let count = width.wrapping_mul(width);
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = zeros(storages)?;
    let g = |storage: usize, column: usize| geometry.get((storage, column));
    let vehicle_a = g(0, 5)? != 0.0;
    let vehicle_b = g(1, 5)? != 0.0;
    for slot in 0..=slots {
        for label in 0..label_trips(count) {
            label_cost.set((slot, label), f64::INFINITY)?;
        }
    }
    let center = corridor.wrapping_mul(width).wrapping_add(corridor);
    label_cost.set((0_usize, center), 0.0)?;
    label_a.set(
        (0_usize, center),
        arrays.soc_path.get((storage_a, 0_usize))?,
    )?;
    label_b.set(
        (0_usize, center),
        arrays.soc_path.get((storage_b, 0_usize))?,
    )?;
    for slot in 0..slots {
        one.load_slot(slot, &arrays)?;
        // Cells of the next slot's current trajectory.
        let (next_a, next_b) = if slot + 1 < slots {
            (
                arrays.soc_path.get((storage_a, slot + 1))?,
                arrays.soc_path.get((storage_b, slot + 1))?,
            )
        } else {
            (soc_final.get(storage_a)?, soc_final.get(storage_b)?)
        };
        for label in 0..label_trips(count) {
            let mut base_cost = label_cost.get((slot, label))?;
            if base_cost.is_infinite() {
                continue;
            }
            let state_a = label_a.get((slot, label))?;
            let state_b = label_b.get((slot, label))?;
            if is_slot(slot, deadlines.get(0_usize)?) {
                base_cost += positive(g(0, 3)? - state_a) * g(0, 4)?;
                if vehicle_values.shape()[1] > 0 {
                    base_cost -= stored_energy_value_in(vehicle_values.sub(0_usize), state_a)?;
                }
            }
            if is_slot(slot, deadlines.get(1_usize)?) {
                base_cost += positive(g(1, 3)? - state_b) * g(1, 4)?;
                if vehicle_values.shape()[1] > 0 {
                    base_cost -= stored_energy_value_in(vehicle_values.sub(1_usize), state_b)?;
                }
            }
            if reserve_wh.shape()[1] > 0 {
                base_cost += positive(reserve_wh.get((0_usize, slot))? - state_a)
                    * reserve_per_wh.get(0_usize)?;
                base_cost += positive(reserve_wh.get((1_usize, slot))? - state_b)
                    * reserve_per_wh.get(1_usize)?;
            }
            for action_a in 0..values_a.shape()[1] {
                let controls_a = values_a.sub(slot).sub(action_a);
                if !is_valid(&valid_a, slot, action_a)?
                    || (is_optional(&valid_a, slot, action_a)?
                        && !usable(controls_a, state_a, g(0, 0)?, g(0, 2)?, vehicle_a)?)
                {
                    continue;
                }
                for action_b in 0..values_b.shape()[1] {
                    let controls_b = values_b.sub(slot).sub(action_b);
                    if !is_valid(&valid_b, slot, action_b)?
                        || (is_optional(&valid_b, slot, action_b)?
                            && !usable(controls_b, state_b, g(1, 0)?, g(1, 2)?, vehicle_b)?)
                    {
                        continue;
                    }
                    for (s, state) in soc.iter_mut().enumerate() {
                        *state = arrays.soc_path.get((s, slot))?;
                    }
                    set_soc(&mut soc, storage_a, state_a)?;
                    set_soc(&mut soc, storage_b, state_b)?;
                    one.set_action(storage_a, batteries, controls_a)?;
                    one.set_action(storage_b, batteries, controls_b)?;
                    let mut cost = one.run_slot(
                        kern,
                        &floors,
                        slot,
                        &mut soc,
                        batteries,
                        pair.import_penalty_per_wh,
                    )?;
                    cost += base_cost
                        + extra_a.get((slot, action_a))?
                        + extra_b.get((slot, action_b))?;
                    let new_a = get_soc(&soc, storage_a)?;
                    let new_b = get_soc(&soc, storage_b)?;
                    let cell_a = cell(new_a, g(0, 0)?, g(0, 1)?)?;
                    let cell_b = cell(new_b, g(1, 0)?, g(1, 1)?)?;
                    let center_a = cell(next_a, g(0, 0)?, g(0, 1)?)?;
                    let center_b = cell(next_b, g(1, 0)?, g(1, 1)?)?;
                    let row = cell_a.wrapping_sub(center_a).wrapping_add(corridor);
                    let column = cell_b.wrapping_sub(center_b).wrapping_add(corridor);
                    if row < 0 || row >= width || column < 0 || column >= width {
                        continue;
                    }
                    let target = row.wrapping_mul(width).wrapping_add(column);
                    let at = (slot + 1, target);
                    if cost < label_cost.get(at)? {
                        label_cost.set(at, cost)?;
                        label_a.set(at, new_a)?;
                        label_b.set(at, new_b)?;
                        back_label.fill(at, label)?;
                        back_action_a.fill(at, int64(action_a))?;
                        back_action_b.fill(at, int64(action_b))?;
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
/// storages)`, a further axis takes each value along it; the entries not computed keep
/// their value (inf in the curve). A count of levels above the width of `levels` reads
/// and writes on into the next slot, as compiled code does.
///
/// # Errors
///
/// `TypingError` before the planner runs for an array of other dimensions than the
/// reference is compiled for (`final_soc` may have more); the `ValueError` of numba for
/// more batteries than storages; what [`run_plan`] and [`thermal_electric_wh`] return;
/// [`eos_models::Error::Undefined`] where the reference reads or writes outside an array.
pub fn thermal_cost_curve(
    kern: &Kern<'_>,
    house: &House<'_>,
    heat: &HeatLevels<'_>,
    final_soc: &mut NdArray<f64>,
) -> Result<NdArray<f64>, Error> {
    let arrays = house.views()?;
    let levels = Unchecked::<f64, 2>::of("levels", heat.levels)?;
    let mut final_soc = LeadingMut::<f64, 4>::of("final_soc", final_soc)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("data[D_OP_HEAT]", heat.data.op_heat)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("data[D_OP_ELECTRIC]", heat.data.op_electric)?;
    let floors = check_kern(kern)?;
    let counts = Unchecked::slice("counts", heat.counts);
    let current_wh = Unchecked::slice("current_wh", heat.current_wh);
    let slots = arrays.slots();
    let storages = arrays.storages();
    let batteries = house.batteries;
    let penalty = heat.import_penalty_per_wh;
    let mut one = OneSlot::new(storages, batteries)?;
    let mut soc = zeros(storages)?;
    let mut curve = NdArray::try_filled_compiled(&[slots, levels.shape()[1], 2], f64::INFINITY)?;
    // The current plan: cost of each slot and the states after it.
    let mut base_cost = zeros(slots)?;
    let mut after = NdArray::try_filled_compiled(&[slots, storages], 0.0)?;
    for (storage, value) in soc.iter_mut().enumerate() {
        *value = arrays.soc_path.get((storage, 0_usize))?;
    }
    for slot in 0..slots {
        one.load_slot(slot, &arrays)?;
        base_cost[slot] = one.run_slot(kern, &floors, slot, &mut soc, batteries, penalty)?;
        for (storage, &value) in soc.iter().enumerate() {
            after[[slot, storage]] = value;
        }
    }
    let mut base_tail = zeros(slots + 1)?;
    for slot in (0..slots).rev() {
        base_tail[slot] = base_tail[slot + 1] + base_cost[slot];
    }
    let mut written = UncheckedMut::<f64, 3>::of("curve", &mut curve)?;
    for slot in 0..slots {
        // range() of a negative count is empty.
        let count = counts.get(slot)?;
        for level in 0..count {
            let heat_w = levels.get((slot, level))?;
            for ramp in 0..2_usize {
                if ramp == 1 && level < count - 1 {
                    continue; // only the top level needs the start (its price per unit of ramp)
                }
                let previous = if ramp == 1 { 0.0 } else { 1.0 };
                let (energy, _) = thermal_electric_wh(heat.data, slot, heat_w, previous)?;
                for (storage, value) in soc.iter_mut().enumerate() {
                    *value = arrays.soc_path.get((storage, slot))?;
                }
                one.load_slot(slot, &arrays)?;
                one.load[0] = arrays.load.get(slot)? - current_wh.get(slot)? + energy;
                let mut total = one.run_slot(kern, &floors, slot, &mut soc, batteries, penalty)?;
                let mut follow = slot + 1;
                while follow < slots {
                    let same = (0..storages)
                        .all(|storage| !differs(soc[storage], after[[follow - 1, storage]]));
                    if same {
                        break;
                    }
                    one.load_slot(follow, &arrays)?;
                    total += one.run_slot(kern, &floors, follow, &mut soc, batteries, penalty)?;
                    follow += 1;
                }
                if follow < slots {
                    total += base_tail[follow];
                    for (storage, value) in soc.iter_mut().enumerate() {
                        *value = after[[slots - 1, storage]];
                    }
                }
                written.set((slot, level, ramp), total)?;
                for (storage, &value) in soc.iter().enumerate() {
                    final_soc.fill([int64(slot), level, int64(ramp), int64(storage)], value)?;
                }
            }
        }
    }
    Ok(curve)
}
