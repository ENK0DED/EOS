//! Simulation of a plan: one pass over the slots of the horizon.
//!
//! Port of `akkudoktoreos/optimization/kernel/core.py`, which is compiled code in the
//! reference.
//!
//! The order within a slot is fixed:
//!
//! 1. Fixed loads: base load, appliances, vehicle charging (a vehicle's charge energy
//!    including its losses is load).
//! 2. Direct consumption from PV (probability table).
//! 3. Batteries cover the remaining load in the order of the inverters (each battery
//!    through its inverter; a battery number of an inverter, not the place of the battery
//!    in its list, decides when its turn is), each up to its discharge ceiling, its
//!    inverter and its state of charge. With a grid import limit, the held ones that shave
//!    peaks then cover only the load above it.
//! 4. PV surplus charges the batteries that may charge from PV, in the order of the
//!    inverters, each up to its PV charge ceiling.
//! 5. What is left is fed in up to the inverter capacity; the rest is curtailed (a loss).
//! 6. Direct marketing: batteries with an export level discharge into the grid.
//! 7. Grid charging of the batteries, in the order of the inverters; its AC energy is load
//!    and grid import. With a grid import limit the batteries that shave peaks come last
//!    and charge only with what is left of the limit. Without a limit (the cap is NaN)
//!    they charge in their turn like the others.
//! 8. Direct marketing and a negative tariff: nothing is fed in, the energy is a loss.
//! 9. A feed-in limit curtails the feed-in (a loss); a grid import limit only reports its
//!    excess.
//!
//! Several inverters pool their capacity: direct consumption is bounded by the sum of the
//! inverter limits and the capacity left afterwards is shared by the inverters in
//! proportion to their limits. Each battery discharges and exports through its own
//! inverter.
//!
//! The 20 arguments of `run_plan` and `run_batch` that describe the problem (the tuple of
//! `simulate.py:_kernel_arguments`) are the fields of [`KernelInputs`], the 6 plan arrays
//! those of [`PlanArrays`] and [`BatchPlanArrays`], with the names of the Python
//! parameters.
//!
//! The list above is that of the Python module, with the order written out as the code
//! has it: the module text says "in their configured order" and that peak shavers "come
//! last" without the condition.
//!
//! A function that fails has already written what the reference wrote before it raised.

use eos_models::Error;
use eos_models::appliance::appliance_load_of_row_wh;
use eos_models::error::{compiled_ints, truth_element};
use eos_models::{inverter as inv, storage as sto};
use eos_numeric::unchecked::{Leading, LeadingMut, Position, Unchecked, UncheckedMut};
use eos_numeric::{NdArray, View2, njit, py};

use crate::selfconsumption::expected_direct_power_w;

/// Entry of the `constants` array: slot duration \[h\].
pub const C_SLOT_H: usize = 0;
/// Entry of the `constants` array: part of slot 0 still ahead.
pub const C_FIRST_SLOT_FRACTION: usize = 1;
/// Entry of the `constants` array: 1.0 with direct marketing, else 0.0.
pub const C_DIRECT_MARKETING: usize = 2;
/// Entry of the `constants` array: grid import limit \[W\], NaN for none.
pub const C_IMPORT_LIMIT_W: usize = 3;
/// Entry of the `constants` array: feed-in limit \[W\], NaN for none.
pub const C_EXPORT_LIMIT_W: usize = 4;

/// Row of the `series` result array: total load \[Wh\].
pub const SR_LOAD: usize = 0;
/// Row of the `series` result array: feed-in \[Wh\].
pub const SR_FEED_IN: usize = 1;
/// Row of the `series` result array: grid import \[Wh\].
pub const SR_IMPORT: usize = 2;
/// Row of the `series` result array: cost \[EUR\].
pub const SR_COST: usize = 3;
/// Row of the `series` result array: revenue \[EUR\].
pub const SR_REVENUE: usize = 4;
/// Row of the `series` result array: losses \[Wh\].
pub const SR_LOSSES: usize = 5;
/// Row of the `series` result array: appliance load \[Wh\].
pub const SR_APPLIANCE: usize = 6;
/// Row of the `series` result array: import above the limit \[Wh\].
pub const SR_IMPORT_EXCESS: usize = 7;
/// Row of the `series` result array: feed-in curtailed by the feed-in limit \[Wh\].
pub const SR_EXPORT_CURTAILED: usize = 8;
/// Row of the `series` result array: sources minus sinks \[Wh\].
pub const SR_BALANCE_RESIDUAL: usize = 9;
/// Row of the `series` result array: charging losses of the vehicles \[Wh\].
pub const SR_VEHICLE_LOSS: usize = 10;
/// Number of rows of the `series` result array (one value per simulated slot).
pub const N_SERIES: usize = 11;

/// Row of the `device` result array: state of charge at the start of the slot \[%\].
pub const DV_SOC_PCT: usize = 0;
/// Row of the `device` result array: state of charge at the start of the slot \[Wh\].
pub const DV_SOC_WH: usize = 1;
/// Row of the `device` result array: energy taken into the storage, before the charging
/// efficiency.
pub const DV_CHARGE_RAW: usize = 2;
/// Row of the `device` result array: energy stored.
pub const DV_CHARGE_STORED: usize = 3;
/// Row of the `device` result array: energy taken out of the storage.
pub const DV_DISCHARGE_RAW: usize = 4;
/// Row of the `device` result array: energy delivered at the DC side.
pub const DV_DISCHARGE_DC: usize = 5;
/// Row of the `device` result array: energy delivered at the AC side (batteries).
pub const DV_DISCHARGE_AC: usize = 6;
/// Row of the `device` result array: raw charge energy from PV surplus.
pub const DV_PV_CHARGE_RAW: usize = 7;
/// Row of the `device` result array: AC energy drawn from the grid for charging.
pub const DV_GRID_CHARGE_AC: usize = 8;
/// Number of rows of the `device` result array (per storage and slot).
pub const N_DEVICE: usize = 9;

/// Entry of the `totals` result array: cost \[EUR\].
pub const TO_COST: usize = 0;
/// Entry of the `totals` result array: revenue \[EUR\].
pub const TO_REVENUE: usize = 1;
/// Entry of the `totals` result array: cost minus revenue \[EUR\].
pub const TO_BALANCE: usize = 2;
/// Entry of the `totals` result array: losses \[Wh\].
pub const TO_LOSSES: usize = 3;
/// Entry of the `totals` result array: import above the limit \[Wh\].
pub const TO_IMPORT_EXCESS: usize = 4;
/// Entry of the `totals` result array: feed-in curtailed by the feed-in limit \[Wh\].
pub const TO_EXPORT_CURTAILED: usize = 5;
/// Number of entries of the `totals` result array.
pub const N_TOTALS: usize = 6;

/// What is given to [`run_plan`] and [`run_batch`]: the arguments of the Python functions
/// from `constants` to `pinned`, in their order.
#[derive(Debug, Clone, Copy)]
pub struct KernelInputs<'a> {
    /// Slot duration, first slot fraction, direct marketing flag, grid limits (`C_*`).
    pub constants: &'a [f64],
    /// PV energy per slot \[Wh\].
    pub pv: &'a [f64],
    /// Base load per slot \[Wh\].
    pub load: &'a [f64],
    /// Import price per slot \[EUR/Wh\].
    pub price: &'a [f64],
    /// Feed-in tariff per slot \[EUR/Wh\].
    pub tariff: &'a [f64],
    /// Mean load axis of the direct consumption table.
    pub load_axis: &'a [f64],
    /// Minute load levels of the table.
    pub load_levels: &'a [f64],
    /// Probabilities of the table.
    pub load_values: &'a NdArray<f64>,
    /// Storage scalars (batteries first, then vehicles).
    pub s_fields: &'a NdArray<f64>,
    /// Storage curves.
    pub s_tables: &'a NdArray<f64>,
    /// Charge levels per storage.
    pub s_rates: &'a NdArray<f64>,
    /// Per storage and slot 1.0 where charging is possible.
    pub s_available: &'a NdArray<f64>,
    /// Per storage and slot the stored energy every discharge stops at \[Wh\] where it is
    /// above the minimum state of charge (a reserve); 0 for none.
    pub s_floor: &'a NdArray<f64>,
    /// Number of batteries; the other storages are vehicles.
    pub batteries: usize,
    /// Inverter scalars.
    pub i_fields: &'a NdArray<f64>,
    /// Inverter curve fractions.
    pub curve_x: &'a NdArray<f64>,
    /// Inverter curve efficiencies.
    pub curve_y: &'a NdArray<f64>,
    /// Appliance cycle energy per slot.
    pub run_energy: &'a NdArray<f64>,
    /// Appliance cycle length.
    pub run_slots: &'a NdArray<i64>,
    /// Appliance fixed load.
    pub pinned: &'a NdArray<f64>,
}

/// The decisions of one plan as [`run_plan`] takes them: the arguments of the Python
/// function from `plan_grid_charge` to `plan_starts`.
#[derive(Debug, Clone, Copy)]
pub struct PlanArrays<'a> {
    /// Battery grid charge levels, `(batteries, slots)`.
    pub plan_grid_charge: View2<'a, f64>,
    /// Battery discharge ceilings, `(batteries, slots)`.
    pub plan_discharge_limit: View2<'a, f64>,
    /// Battery PV charge ceilings, `(batteries, slots)`.
    pub plan_pv_charge: View2<'a, f64>,
    /// Battery grid export levels, `(batteries, slots)`.
    pub plan_export: View2<'a, f64>,
    /// Vehicle charge levels, `(vehicles, slots)`.
    pub plan_vehicle_charge: View2<'a, f64>,
    /// Appliance start slots, `(appliances, cycles)`.
    pub plan_starts: View2<'a, i64>,
}

/// The decisions of many plans as [`run_batch`] takes them: the arguments of the Python
/// function from `plans_grid_charge` to `plans_starts`, each with the plans as first axis.
#[derive(Debug, Clone, Copy)]
pub struct BatchPlanArrays<'a> {
    /// Battery grid charge levels, `(plans, batteries, slots)`.
    pub plans_grid_charge: &'a NdArray<f64>,
    /// Battery discharge ceilings, `(plans, batteries, slots)`.
    pub plans_discharge_limit: &'a NdArray<f64>,
    /// Battery PV charge ceilings, `(plans, batteries, slots)`.
    pub plans_pv_charge: &'a NdArray<f64>,
    /// Battery grid export levels, `(plans, batteries, slots)`.
    pub plans_export: &'a NdArray<f64>,
    /// Vehicle charge levels, `(plans, vehicles, slots)`.
    pub plans_vehicle_charge: &'a NdArray<f64>,
    /// Appliance start slots, `(plans, appliances, cycles)`.
    pub plans_starts: &'a NdArray<i64>,
}

impl<'a> BatchPlanArrays<'a> {
    /// Returns the arrays of one plan as compiled code takes them: `plans_x[plan]` without
    /// a check. For a plan an array does not hold, the view lies outside its plane, and
    /// reading it gives what [`eos_numeric::unchecked`] describes.
    ///
    /// The arguments `plans_grid_charge[plan]` to `plans_starts[plan]` of the call of
    /// `run_plan` in `core.py:run_batch`.
    ///
    /// # Errors
    ///
    /// `TypingError` if an array does not have three dimensions.
    pub fn plan(&self, plan: usize) -> Result<PlanArrays<'a>, Error> {
        Ok(PlanArrays {
            plan_grid_charge: View2::plane_unchecked(
                "plans_grid_charge",
                self.plans_grid_charge,
                plan,
            )?,
            plan_discharge_limit: View2::plane_unchecked(
                "plans_discharge_limit",
                self.plans_discharge_limit,
                plan,
            )?,
            plan_pv_charge: View2::plane_unchecked("plans_pv_charge", self.plans_pv_charge, plan)?,
            plan_export: View2::plane_unchecked("plans_export", self.plans_export, plan)?,
            plan_vehicle_charge: View2::plane_unchecked(
                "plans_vehicle_charge",
                self.plans_vehicle_charge,
                plan,
            )?,
            plan_starts: View2::plane_unchecked("plans_starts", self.plans_starts, plan)?,
        })
    }
}

/// The decisions of one plan as compiled code reads them.
struct PlanViews<'a> {
    grid_charge: Unchecked<'a, f64, 2>,
    discharge_limit: View2<'a, f64>,
    pv_charge: Unchecked<'a, f64, 2>,
    export: Unchecked<'a, f64, 2>,
    vehicle_charge: Unchecked<'a, f64, 2>,
    starts: Unchecked<'a, i64, 2>,
}

impl<'a> PlanViews<'a> {
    /// Returns the views of the arrays of one plan.
    fn of(plan: &PlanArrays<'a>) -> Self {
        Self {
            grid_charge: plan.plan_grid_charge.unchecked("plan_grid_charge"),
            discharge_limit: plan.plan_discharge_limit,
            pv_charge: plan.plan_pv_charge.unchecked("plan_pv_charge"),
            export: plan.plan_export.unchecked("plan_export"),
            vehicle_charge: plan.plan_vehicle_charge.unchecked("plan_vehicle_charge"),
            starts: plan.plan_starts.unchecked("plan_starts"),
        }
    }
}

/// The decisions of many plans as compiled code reads them.
struct BatchViews<'a> {
    grid_charge: Unchecked<'a, f64, 3>,
    discharge_limit: Unchecked<'a, f64, 3>,
    pv_charge: Unchecked<'a, f64, 3>,
    export: Unchecked<'a, f64, 3>,
    vehicle_charge: Unchecked<'a, f64, 3>,
    starts: Unchecked<'a, i64, 3>,
}

impl<'a> BatchViews<'a> {
    /// Returns the views; an array of a number of dimensions the reference is not compiled
    /// for is an error. Measured for every array and 0 to 5 dimensions (numba 0.68.1): each
    /// needs three. The PV charge ceilings are numbers the code calculates with, so a part
    /// of more dimensions does not compile (`kernel/core/run_batch_given` "many: PV charge
    /// permissions with a last dimension of 1").
    fn of(plans: &BatchPlanArrays<'a>) -> Result<Self, Error> {
        Ok(Self {
            grid_charge: Unchecked::of("plans_grid_charge", plans.plans_grid_charge)?,
            discharge_limit: Unchecked::of("plans_discharge_limit", plans.plans_discharge_limit)?,
            pv_charge: Unchecked::of("plans_pv_charge", plans.plans_pv_charge)?,
            export: Unchecked::of("plans_export", plans.plans_export)?,
            vehicle_charge: Unchecked::of("plans_vehicle_charge", plans.plans_vehicle_charge)?,
            starts: Unchecked::of("plans_starts", plans.plans_starts)?,
        })
    }

    /// Returns the arrays of one plan: `plans_x[plan]` without a check.
    fn plan(&self, plan: usize) -> PlanViews<'a> {
        PlanViews {
            grid_charge: self.grid_charge.sub(plan),
            discharge_limit: self.discharge_limit.sub(plan).into(),
            pv_charge: self.pv_charge.sub(plan),
            export: self.export.sub(plan),
            vehicle_charge: self.vehicle_charge.sub(plan),
            starts: self.starts.sub(plan),
        }
    }
}

/// Returns `part == 0.0` as the condition of an `if` in compiled code, for the part
/// `a[i, j]` of an array.
///
/// Of an array with exactly the dimensions the code has positions for, the part is one
/// number. Of one with more it is an array, and numba compiles the comparison of an array
/// and takes its truth value (measured on numba 0.68.1): the comparison of its element if
/// it has one, else the `ValueError` of numpy.
fn is_zero(part: &[f64]) -> Result<bool, Error> {
    Ok(truth_element(part)? == 0.0)
}

// The search simulates one slot per action and state-of-charge node. Keep the
// fourteen short work arrays of those calls on the stack. Preserve the exact
// slice length, including for a problem without storages or inverters.
const INLINE_LEN: usize = 8;

enum Scratch {
    Inline { data: [f64; INLINE_LEN], len: usize },
    Heap(Vec<f64>),
}

impl std::ops::Deref for Scratch {
    type Target = [f64];

    fn deref(&self) -> &[f64] {
        match self {
            Self::Inline { data, len } => &data[..*len],
            Self::Heap(data) => data,
        }
    }
}

impl std::ops::DerefMut for Scratch {
    fn deref_mut(&mut self) -> &mut [f64] {
        match self {
            Self::Inline { data, len } => &mut data[..*len],
            Self::Heap(data) => data,
        }
    }
}

/// Returns `np.zeros(length)` of compiled code.
///
/// # Errors
///
/// What [`NdArray::try_filled_compiled`] returns: the lengths here are those of arrays, and
/// an array without elements can have a length no memory holds.
fn zeros(length: usize) -> Result<Scratch, Error> {
    if length <= INLINE_LEN {
        return Ok(Scratch::Inline {
            data: [0.0; INLINE_LEN],
            len: length,
        });
    }
    Ok(Scratch::Heap(
        NdArray::try_filled_compiled(&[length], 0.0)?.into_vec(),
    ))
}

/// Returns `array[index]` of a one-dimensional array as compiled code reads it.
fn read(array: &'static str, values: &[f64], index: impl Position) -> Result<f64, Error> {
    Ok(Unchecked::slice(array, values).get(index)?)
}

/// Writes `array[index]` of a one-dimensional array as compiled code does.
fn write(
    array: &'static str,
    values: &mut [f64],
    index: impl Position,
    value: f64,
) -> Result<(), Error> {
    Ok(UncheckedMut::slice(array, values).set(index, value)?)
}

/// Returns the battery of an inverter as the field holds it: negative for none.
fn battery_of(i_fields: Unchecked<'_, f64, 2>, inverter: usize) -> Result<i64, Error> {
    Ok(py::njit_int(i_fields.get([inverter, inv::F_BATTERY])?))
}

/// Returns a battery number that was checked not to be negative as an index.
fn storage_index(battery: i64) -> usize {
    usize::try_from(battery).expect("checked not to be negative")
}

/// Returns the AC export bound of a battery's rated discharge at the selected level.
///
/// Port of `core.py:rated_export_energy_ac_wh`, compiled code.
///
/// # Errors
///
/// `ZeroDivisionError` if the battery has an efficiency curve and `scale` is 0. See
/// [`Error`] for an inverter or a battery outside the arrays.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn rated_export_energy_ac_wh(
    s_fields: &NdArray<f64>,
    s_tables: &NdArray<f64>,
    i_fields: &NdArray<f64>,
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    battery: usize,
    export_factor: f64,
    slot_h: f64,
    scale: f64,
) -> Result<f64, Error> {
    check_dimensions(s_fields, s_tables, i_fields, curve_x, curve_y)?;
    compiled_ints(&[inverter, battery])?;
    let rated_dc =
        sto::rated_discharge_energy_dc_wh(s_fields, s_tables, battery, scale)? * export_factor;
    Ok(rated_dc
        * inv::dc_to_ac_efficiency_at(
            i_fields, curve_x, curve_y, inverter, rated_dc, slot_h, scale,
        )?)
}

/// Checks the number of dimensions of the arrays of [`KernelInputs`], as numba does when
/// it compiles `run_plan` or `run_batch` for them: before the function runs, so also for a
/// batch without plans. Measured for every array and 0 to 5 dimensions (numba 0.68.1):
/// each needs the dimensions of the reference, and `s_available` two or more.
///
/// [`run_batch`] runs this check first. A compiled function of another module that calls
/// `run_plan` (numba compiles the nested kernel with it) runs it before anything else.
///
/// # Errors
///
/// `TypingError` for the first array of another number of dimensions.
pub fn check_inputs(inputs: &KernelInputs<'_>) -> Result<(), Error> {
    check_dimensions(
        inputs.s_fields,
        inputs.s_tables,
        inputs.i_fields,
        inputs.curve_x,
        inputs.curve_y,
    )?;
    let _: Leading<'_, f64, 2> = Leading::of("s_available", inputs.s_available)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("s_floor", inputs.s_floor)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("s_rates", inputs.s_rates)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("load_values", inputs.load_values)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("run_energy", inputs.run_energy)?;
    let _: Unchecked<'_, i64, 1> = Unchecked::of("run_slots", inputs.run_slots)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("pinned", inputs.pinned)?;
    Ok(())
}

/// Checks the number of dimensions of the storage and inverter arrays, as numba does
/// before it runs a function.
fn check_dimensions(
    s_fields: &NdArray<f64>,
    s_tables: &NdArray<f64>,
    i_fields: &NdArray<f64>,
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
) -> Result<(), Error> {
    let _: Unchecked<'_, f64, 2> = Unchecked::of("s_fields", s_fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("s_tables", s_tables)?;
    let _: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", i_fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("curve_x", curve_x)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("curve_y", curve_y)?;
    Ok(())
}

/// Discharges a battery through its inverter to deliver `requested_ac_wh` at the AC side.
///
/// Port of `core.py:discharge_to_ac`, compiled code.
///
/// `floor_wh` is the discharge floor of the battery in this slot (see
/// [`eos_models::storage::discharge`]); the Python default is 0.
///
/// Returns `(delivered_ac_wh, losses_wh)` including the discharge and the inverter losses.
///
/// # Errors
///
/// `ZeroDivisionError` if an efficiency of the inverter or of the battery is 0, if the
/// battery has an efficiency curve and `scale` is 0, and if two neighbouring points of the
/// inverter's curve have the same load fraction. The last one is raised after the battery
/// was discharged: its state and its counters stay changed. See [`Error`] for an inverter
/// or a battery outside the arrays.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn discharge_to_ac(
    s_fields: &NdArray<f64>,
    s_tables: &NdArray<f64>,
    soc: &mut [f64],
    discharged_raw: &mut [f64],
    discharged_dc: &mut [f64],
    i_fields: &NdArray<f64>,
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    battery: usize,
    requested_ac_wh: f64,
    limit_factor: f64,
    slot_h: f64,
    scale: f64,
    floor_wh: f64,
) -> Result<(f64, f64), Error> {
    check_dimensions(s_fields, s_tables, i_fields, curve_x, curve_y)?;
    let i_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", i_fields)?;
    compiled_ints(&[inverter, battery])?;
    if requested_ac_wh <= 0.0 || limit_factor <= 0.0 {
        return Ok((0.0, 0.0));
    }
    let points = py::njit_int(i_fields_at.get([inverter, inv::F_DC_TO_AC_POINTS])?);
    let efficiency = if points == 0 {
        i_fields_at.get([inverter, inv::F_DC_TO_AC_EFFICIENCY])?
    } else {
        inv::dc_to_ac_efficiency_at(
            i_fields,
            curve_x,
            curve_y,
            inverter,
            requested_ac_wh,
            slot_h,
            scale,
        )?
    };
    let dc_request = njit::true_div(requested_ac_wh, efficiency)?;
    let (delivered_dc, discharge_losses) = sto::discharge(
        s_fields,
        s_tables,
        soc,
        discharged_raw,
        discharged_dc,
        battery,
        dc_request,
        slot_h,
        scale,
        limit_factor,
        floor_wh,
    )?;
    // A limited discharge is converted with the efficiency at the AC energy actually
    // delivered.
    let delivered_ac = if points > 0 && delivered_dc < dc_request * (1.0 - 1e-12) {
        inv::solve_ac_for_dc_energy(
            curve_x,
            curve_y,
            inverter,
            usize::try_from(points).expect("checked to be positive"),
            delivered_dc,
            i_fields_at.get([inverter, inv::F_MAX_POWER_W])? * slot_h * scale,
            requested_ac_wh,
        )?
    } else {
        delivered_dc * efficiency
    };
    Ok((
        delivered_ac,
        discharge_losses + (delivered_dc - delivered_ac),
    ))
}

/// Returns the standby demand of the inverters that are idle in a slot without PV \[Wh\].
///
/// Port of `core.py:idle_standby_wh`, compiled code.
///
/// An inverter is idle without a battery, and while its battery neither discharged nor is
/// to be charged from the grid. An inverter whose planned charge comes to nothing, e.g. of
/// a full battery, does not count here. `left_out` is an inverter that does not count, -1
/// for none.
///
/// # Errors
///
/// `TypingError` for inverter fields of another number of dimensions than two. See
/// [`Error`] for a battery number or an array length that makes the compiled code read
/// outside an array.
pub fn idle_standby_wh(
    i_fields: &NdArray<f64>,
    grid_factor: &[f64],
    discharged_raw: &[f64],
    slot_h: f64,
    scale: f64,
    left_out: i64,
) -> Result<f64, Error> {
    let i_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", i_fields)?;
    idle_standby_of(
        i_fields_at,
        grid_factor,
        discharged_raw,
        slot_h,
        scale,
        left_out,
    )
}

/// [`idle_standby_wh`] on the view of the inverter fields.
fn idle_standby_of(
    i_fields_at: Unchecked<'_, f64, 2>,
    grid_factor: &[f64],
    discharged_raw: &[f64],
    slot_h: f64,
    scale: f64,
    left_out: i64,
) -> Result<f64, Error> {
    let mut standby_wh = 0.0;
    for inverter in 0..i_fields_at.shape()[0] {
        let battery = battery_of(i_fields_at, inverter)?;
        if i64::try_from(inverter).is_ok_and(|number| number == left_out) {
            continue;
        }
        if battery >= 0
            && (read("grid_factor", grid_factor, inverter)? > 0.0
                || read("discharged_raw", discharged_raw, battery)? > 0.0)
        {
            continue;
        }
        standby_wh += i_fields_at.get([inverter, inv::F_STANDBY_POWER_W])? * slot_h * scale;
    }
    Ok(standby_wh)
}

/// Discharges the held batteries that shave peaks to cover the import above the limit.
///
/// Port of `core.py:shave_peak`, compiled code.
///
/// Only for a grid with an import limit. `floor_wh` is the discharge floor per storage in
/// this slot. `count_standby`: the standby of the idle inverters is added to the import
/// later (no PV), so it takes its part of the limit. A battery that discharges ends the
/// standby of its own inverter.
///
/// Returns `(import_wh, losses_wh)`: the import that is left and the losses.
///
/// # Errors
///
/// `ZeroDivisionError` like [`discharge_to_ac`]; the batteries before the failing one are
/// discharged, and the failing one as far as [`discharge_to_ac`] got. See [`Error`] for a
/// battery number, a slot or an array length that makes the compiled code read outside an
/// array.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn shave_peak(
    s_fields: &NdArray<f64>,
    s_tables: &NdArray<f64>,
    soc: &mut [f64],
    discharged_raw: &mut [f64],
    discharged_dc: &mut [f64],
    discharged_ac: &mut [f64],
    i_fields: &NdArray<f64>,
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    plan_discharge_limit: View2<'_, f64>,
    grid_factor: &[f64],
    spare: &mut [f64],
    slot: usize,
    import_wh: f64,
    import_cap: f64,
    count_standby: bool,
    slot_h: f64,
    scale: f64,
    floor_wh: &[f64],
) -> Result<(f64, f64), Error> {
    check_dimensions(s_fields, s_tables, i_fields, curve_x, curve_y)?;
    let s_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("s_fields", s_fields)?;
    let i_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", i_fields)?;
    compiled_ints(&[slot])?;
    let plan_discharge_limit_at = plan_discharge_limit.unchecked("plan_discharge_limit");
    let mut import_wh = import_wh;
    let mut losses_wh = 0.0;
    for inverter in 0..i_fields_at.shape()[0] {
        let battery = battery_of(i_fields_at, inverter)?;
        if battery < 0 {
            continue;
        }
        let battery = storage_index(battery);
        if s_fields_at.get([battery, sto::F_PEAK_SHAVING])? == 0.0
            || plan_discharge_limit_at.get([battery, slot])? > 0.0
            || read("spare", spare, inverter)? <= 0.0
        {
            continue;
        }
        let mut target_wh = import_cap;
        if count_standby {
            let own = i64::try_from(inverter).expect("an inverter of an array");
            target_wh -=
                idle_standby_of(i_fields_at, grid_factor, discharged_raw, slot_h, scale, own)?;
            if import_wh <= target_wh {
                // held, it adds the standby of its own inverter
                target_wh = import_cap
                    - idle_standby_of(i_fields_at, grid_factor, discharged_raw, slot_h, scale, -1)?;
            }
            target_wh = py::max(target_wh, 0.0);
        }
        let above = import_wh > target_wh;
        if !above {
            continue;
        }
        let excess = import_wh - target_wh;
        let left = read("spare", spare, inverter)?;
        let (delivered, losses) = discharge_to_ac(
            s_fields,
            s_tables,
            soc,
            discharged_raw,
            discharged_dc,
            i_fields,
            curve_x,
            curve_y,
            inverter,
            battery,
            if left < excess { left } else { excess },
            1.0,
            slot_h,
            scale,
            read("floor_wh", floor_wh, battery)?,
        )?;
        let delivered_before = read("discharged_ac", discharged_ac, battery)?;
        write(
            "discharged_ac",
            discharged_ac,
            battery,
            delivered_before + delivered,
        )?;
        // `>=`: a delivery that is exactly the excess minus the tolerance counts as
        // covering it.
        if delivered >= excess * (1.0 - 1e-12) {
            import_wh = target_wh; // no rounding residue above the limit
        } else {
            import_wh -= delivered;
        }
        let left = read("spare", spare, inverter)?;
        write("spare", spare, inverter, py::max(left - delivered, 0.0))?;
        losses_wh += losses;
    }
    Ok((import_wh, losses_wh))
}

/// Simulates the slots `start_slot ... slots - 1` of a plan.
///
/// Port of `core.py:run_plan`, compiled code.
///
/// - `start_slot`: first simulated slot.
/// - `soc`: state of charge per storage at the start of `start_slot` \[Wh\]; updated to
///   the state after the last slot.
/// - `inputs`: what is given, see [`KernelInputs`].
/// - `plan`: what is decided, see [`PlanArrays`].
/// - `series`: result `(N_SERIES, slots - start_slot)`.
/// - `device`: result `(storages, N_DEVICE, slots - start_slot)`.
/// - `totals`: result `(N_TOTALS,)`.
/// - `slot_soc_wh`: optional reference state per storage at the start of every simulated
///   slot; the Python default is `None`.
/// - `rated_export_limit_wh`: AC export ceiling of the battery/inverter pair \[Wh\]. The
///   lookahead supplies it when simulating several physical pairs as one pooled device;
///   the Python default is `inf`.
///
/// # Errors
///
/// `ZeroDivisionError` where the reference divides by zero: an efficiency of 0, a slot of
/// no duration with PV and load, a direct consumption table whose axis has two equal
/// values, two neighbouring points of an inverter curve with the same load fraction. The
/// results hold what was written before: the slots before the failing one, and of the
/// failing slot the state at its start (`DV_SOC_WH`, `DV_SOC_PCT`) and the state of charge
/// as far as the slot got (a division after a charge or discharge leaves it changed).
///
/// The compiled reference does not check an index. So an array that is too small (a plan
/// with fewer rows than batteries, a result array for fewer slots, a state of charge for
/// fewer storages), a battery number of an inverter beyond the storages, a NaN in a place
/// that becomes a table index: each reads or writes at the offset
/// [`eos_numeric::unchecked`] describes. Inside the array that is what the reference does
/// too, and the result is the same; outside it the result is [`Error::Undefined`], with
/// everything written before.
///
/// `TypingError` for an array of a number of dimensions the reference is not compiled
/// for, then `OverflowError` for a `start_slot` or a number of batteries above `i64::MAX`.
/// Every array needs its dimensions, except three whose parts the reference only assigns a
/// number to or compares (measured, see [`eos_numeric::unchecked`]): `series` can have
/// more than two and `device` more than three, and a result is then written to every
/// element of its part (`series` of shape `(11, 1, 2)` gets each value twice);
/// `s_available` can have more than two, and a part of one element counts as that element
/// (of none or of several, the `ValueError` of numpy for the truth value of an array,
/// raised in the slot that looks at it).
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn run_plan(
    start_slot: usize,
    soc: &mut [f64],
    inputs: &KernelInputs<'_>,
    plan: &PlanArrays<'_>,
    series: &mut NdArray<f64>,
    device: &mut NdArray<f64>,
    totals: &mut [f64],
    slot_soc_wh: Option<&NdArray<f64>>,
    rated_export_limit_wh: f64,
) -> Result<(), Error> {
    run_plan_into(
        start_slot,
        soc,
        inputs,
        &PlanViews::of(plan),
        series,
        device,
        LeadingMut::slice("totals", totals),
        slot_soc_wh,
        rated_export_limit_wh,
    )
}

/// Simulates a plan like [`run_plan`], with the plan and the totals as compiled code hands
/// them over from `run_batch`: `plans_x[plan]` and `totals[plan]`, parts that are not
/// checked to exist and that can have more dimensions (see [`run_batch`]).
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
fn run_plan_into(
    start_slot: usize,
    soc: &mut [f64],
    inputs: &KernelInputs<'_>,
    plan: &PlanViews<'_>,
    series: &mut NdArray<f64>,
    device: &mut NdArray<f64>,
    mut totals: LeadingMut<'_, f64, 1>,
    slot_soc_wh: Option<&NdArray<f64>>,
    rated_export_limit_wh: f64,
) -> Result<(), Error> {
    let KernelInputs {
        constants,
        pv,
        load,
        price,
        tariff,
        load_axis,
        load_levels,
        load_values,
        s_fields,
        s_tables,
        s_rates,
        s_available,
        s_floor,
        batteries,
        i_fields,
        curve_x,
        curve_y,
        run_energy,
        run_slots,
        pinned,
    } = *inputs;
    // numba fixes the number of dimensions of every array before the function runs, and
    // converts the ints after that.
    check_inputs(inputs)?;
    let s_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("s_fields", s_fields)?;
    let i_fields_at: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", i_fields)?;
    let s_available_at: Leading<'_, f64, 2> = Leading::of("s_available", s_available)?;
    let s_floor_at: Unchecked<'_, f64, 2> = Unchecked::of("s_floor", s_floor)?;
    let run_slots_at: Unchecked<'_, i64, 1> = Unchecked::of("run_slots", run_slots)?;
    let mut series: LeadingMut<'_, f64, 2> = LeadingMut::of("series", series)?;
    let mut device: LeadingMut<'_, f64, 3> = LeadingMut::of("device", device)?;
    let slot_soc_wh = match slot_soc_wh {
        Some(reference) => Some(Unchecked::<f64, 2>::of("slot_soc_wh", reference)?),
        None => None,
    };
    compiled_ints(&[start_slot, batteries])?;
    let constants = Unchecked::slice("constants", constants);
    let pv = Unchecked::slice("pv", pv);
    let load = Unchecked::slice("load", load);
    let price = Unchecked::slice("price", price);
    let tariff = Unchecked::slice("tariff", tariff);
    let plan_grid_charge_at = plan.grid_charge;
    let plan_discharge_limit = plan.discharge_limit;
    let plan_discharge_limit_at = plan_discharge_limit.unchecked("plan_discharge_limit");
    let plan_pv_charge_at = plan.pv_charge;
    let plan_export_at = plan.export;
    let plan_vehicle_charge_at = plan.vehicle_charge;
    let plan_starts_at = plan.starts;

    let slots = pv.shape()[0];
    let storages = s_fields_at.shape()[0];
    let inverters = i_fields_at.shape()[0];
    let slot_h = constants.get(C_SLOT_H)?;
    let first_slot_fraction = constants.get(C_FIRST_SLOT_FRACTION)?;
    let direct_marketing = constants.get(C_DIRECT_MARKETING)? != 0.0;
    let import_limit_w = constants.get(C_IMPORT_LIMIT_W)?;
    let export_limit_w = constants.get(C_EXPORT_LIMIT_W)?;

    // Appliance load per slot, summed over the appliances in order. The order shows in the
    // last bit of the sum.
    let appliances = run_slots_at.shape()[0];
    let mut appliance_total = zeros(slots)?;
    let mut appliance_curve = zeros(slots)?;
    for appliance in 0..appliances {
        appliance_load_of_row_wh(
            run_energy,
            run_slots,
            pinned,
            plan_starts_at.sub(appliance),
            appliance,
            slots,
            &mut appliance_curve,
        )?;
        for slot in 0..slots {
            appliance_total[slot] += appliance_curve[slot];
        }
    }

    let mut discharged_raw = zeros(storages)?;
    let mut discharged_dc = zeros(storages)?;
    let mut charged_raw = zeros(storages)?;
    let mut charged_stored = zeros(storages)?;
    let mut charge_cap = zeros(storages)?;
    let mut pv_charged_raw = zeros(storages)?;
    let mut grid_charged_ac = zeros(storages)?;
    let mut grid_factor = zeros(inverters)?;
    let mut spare = zeros(inverters)?;
    let mut discharged_ac = zeros(storages)?;
    let mut soc_before = zeros(storages)?;
    let mut floor_wh = zeros(storages)?;

    let mut total_cost = 0.0;
    let mut total_revenue = 0.0;
    let mut total_losses = 0.0;
    let mut total_import_excess = 0.0;
    let mut total_export_curtailed = 0.0;

    for slot in start_slot..slots {
        let index = slot - start_slot;
        let scale = if slot == 0 { first_slot_fraction } else { 1.0 };
        for storage in 0..storages {
            if let Some(reference) = slot_soc_wh {
                write("soc", soc, storage, reference.get([storage, index])?)?;
            }
            discharged_raw[storage] = 0.0;
            discharged_dc[storage] = 0.0;
            charged_raw[storage] = 0.0;
            charged_stored[storage] = 0.0;
            charge_cap[storage] = f64::INFINITY;
            pv_charged_raw[storage] = 0.0;
            grid_charged_ac[storage] = 0.0;
            discharged_ac[storage] = 0.0;
            let soc_wh = read("soc", soc, storage)?;
            soc_before[storage] = soc_wh;
            floor_wh[storage] = s_floor_at.get([storage, slot])?;
            let capacity = s_fields_at.get([storage, sto::F_CAPACITY_WH])?;
            device.fill([storage, DV_SOC_WH, index], soc_wh)?;
            device.fill(
                [storage, DV_SOC_PCT, index],
                if capacity > 0.0 {
                    soc_wh / capacity * 100.0
                } else {
                    0.0
                },
            )?;
        }

        let mut consumption = load.get(slot)?;
        let mut slot_losses = 0.0;
        let mut vehicle_loss = 0.0;
        let mut vehicle_input = 0.0;
        if appliances > 0 {
            consumption += appliance_total[slot];
        }
        let base_and_appliance = consumption;
        for vehicle in 0..storages.saturating_sub(batteries) {
            let storage = batteries + vehicle;
            let mut factor = plan_vehicle_charge_at.get([vehicle, slot])?;
            if is_zero(s_available_at.part([storage, slot])?)? {
                factor = 0.0;
            }
            // `>`: a level of 0 does not call the charging, which would divide by an
            // efficiency of 0.
            if factor > 0.0 {
                let (stored, losses) = sto::charge(
                    s_fields,
                    s_tables,
                    s_rates,
                    soc,
                    &mut charged_raw,
                    &mut charged_stored,
                    &charge_cap,
                    storage,
                    0.0,
                    factor,
                    true,
                    slot_h,
                    scale,
                )?;
                // The charger takes the raw input, not only the energy stored.
                consumption += stored + losses;
                vehicle_input += stored + losses;
                slot_losses += losses;
                vehicle_loss += losses;
            }
        }

        // AC charge level of each inverter's battery, capped by its AC charge limit.
        for inverter in 0..inverters {
            grid_factor[inverter] = 0.0;
            let battery = battery_of(i_fields_at, inverter)?;
            if battery < 0 {
                continue;
            }
            let battery = storage_index(battery);
            let mut factor = plan_grid_charge_at.get([battery, slot])?;
            if factor != 0.0 {
                factor = inv::ac_charge_factor(
                    i_fields,
                    s_fields_at.get([battery, sto::F_MAX_CHARGE_W])?,
                    inverter,
                    factor,
                )?;
            }
            grid_factor[inverter] = factor;
            if factor > 0.0 && i_fields_at.get([inverter, inv::F_AC_LIMITS_TOTAL_CHARGE])? != 0.0 {
                // The setpoint caps the total charge power, PV included.
                let cap =
                    s_fields_at.get([battery, sto::F_MAX_CHARGE_W])? * slot_h * scale * factor;
                let cap = py::max(cap, 0.0);
                if cap < read("charge_cap", &charge_cap, battery)? {
                    write("charge_cap", &mut charge_cap, battery, cap)?;
                }
            }
        }

        // --- Inverter: direct consumption, discharge, PV charging, feed-in ---
        let generation = py::max(pv.get(slot)?, 0.0);
        let demand = py::max(consumption, 0.0);
        let mut capacity_total = 0.0;
        for inverter in 0..inverters {
            capacity_total += i_fields_at.get([inverter, inv::F_MAX_POWER_W])? * slot_h * scale;
        }
        let slot_hours = slot_h * scale;
        let mut direct_pv = 0.0;
        if generation > 0.0 && demand > 0.0 {
            let expected_w = expected_direct_power_w(
                njit::true_div(demand, slot_hours)?,
                njit::true_div(generation, slot_hours)?,
                load_axis,
                load_levels,
                load_values,
            )?;
            direct_pv = expected_w * slot_hours;
        }
        direct_pv = py::max(direct_pv, 0.0);
        direct_pv = py::min(direct_pv, generation);
        direct_pv = py::min(direct_pv, demand);
        direct_pv = py::min(direct_pv, capacity_total);
        let mut remaining_load = py::max(demand - direct_pv, 0.0);
        let pv_surplus = py::max(generation - direct_pv, 0.0);
        let capacity_left = py::max(capacity_total - direct_pv, 0.0);
        for inverter in 0..inverters {
            if inverters == 1 {
                spare[inverter] = capacity_left;
            } else if capacity_total == 0.0 {
                // every inverter is derated to zero power
                spare[inverter] = 0.0;
            } else {
                let share = i_fields_at.get([inverter, inv::F_MAX_POWER_W])? * slot_h * scale
                    / capacity_total;
                spare[inverter] = capacity_left * share;
            }
        }

        let mut losses_inverter = 0.0;
        let mut feed_in = 0.0;
        // A feed-in limit is physical (NaN: none, every comparison with it is false).
        let export_cap = export_limit_w * slot_h * scale;
        // Batteries cover the remaining load.
        for inverter in 0..inverters {
            let battery = battery_of(i_fields_at, inverter)?;
            // `<=` for the load: with nothing left to cover, discharge_to_ac returns
            // (0.0, 0.0) for the request of 0 at once, so `<` gives the same slot.
            if battery < 0 || remaining_load <= 0.0 || spare[inverter] <= 0.0 {
                continue;
            }
            let battery = storage_index(battery);
            let requested = if spare[inverter] < remaining_load {
                spare[inverter]
            } else {
                remaining_load
            };
            let (delivered, losses) = discharge_to_ac(
                s_fields,
                s_tables,
                soc,
                &mut discharged_raw,
                &mut discharged_dc,
                i_fields,
                curve_x,
                curve_y,
                inverter,
                battery,
                requested,
                plan_discharge_limit_at.get([battery, slot])?,
                slot_h,
                scale,
                read("floor_wh", &floor_wh, battery)?,
            )?;
            let delivered_before = read("discharged_ac", &discharged_ac, battery)?;
            write(
                "discharged_ac",
                &mut discharged_ac,
                battery,
                delivered_before + delivered,
            )?;
            remaining_load = py::max(remaining_load - delivered, 0.0);
            spare[inverter] = py::max(spare[inverter] - delivered, 0.0);
            losses_inverter += losses;
        }
        // Held batteries that shave peaks cover only the load above the import limit (NaN:
        // none), before PV is charged and fed in. They do not cover the grid charging of
        // other batteries: it stays an excess with its penalty.
        let import_cap = import_limit_w * slot_h * scale;
        let limited = !import_cap.is_nan();
        if limited {
            let (shaved_load, losses) = shave_peak(
                s_fields,
                s_tables,
                soc,
                &mut discharged_raw,
                &mut discharged_dc,
                &mut discharged_ac,
                i_fields,
                curve_x,
                curve_y,
                plan_discharge_limit,
                &grid_factor,
                &mut spare,
                slot,
                remaining_load,
                import_cap,
                generation == 0.0,
                slot_h,
                scale,
                &floor_wh,
            )?;
            remaining_load = shaved_load;
            losses_inverter += losses;
        }
        let mut grid_import = remaining_load;

        if pv_surplus != 0.0 {
            let mut remaining_surplus = pv_surplus;
            for inverter in 0..inverters {
                let battery = battery_of(i_fields_at, inverter)?;
                if battery < 0 || remaining_surplus <= 0.0 {
                    continue;
                }
                let battery = storage_index(battery);
                let pv_ceiling = plan_pv_charge_at.get([battery, slot])?;
                if pv_ceiling <= 0.0 {
                    continue;
                }
                let mut offered = remaining_surplus;
                // 1 leaves only the limits of the battery itself
                if pv_ceiling < 1.0 {
                    let ceiling_wh = pv_ceiling
                        * s_fields_at.get([battery, sto::F_MAX_CHARGE_W])?
                        * slot_h
                        * scale;
                    if ceiling_wh < offered {
                        offered = ceiling_wh;
                    }
                }
                let (stored, losses) = sto::charge(
                    s_fields,
                    s_tables,
                    s_rates,
                    soc,
                    &mut charged_raw,
                    &mut charged_stored,
                    &charge_cap,
                    battery,
                    offered,
                    0.0,
                    false,
                    slot_h,
                    scale,
                )?;
                remaining_surplus = remaining_surplus - stored - losses;
                if remaining_surplus < 0.0 {
                    // Not reached. The battery was offered at most the surplus r and took
                    // a raw input x <= r (or any x if one of them is NaN, and then the test is
                    // false); the losses are fl(x - stored). Subtraction rounds
                    // monotonically, so fl(r - stored) >= fl(x - stored) = losses, and the
                    // difference of the two is not negative.
                    remaining_surplus = 0.0;
                }
                losses_inverter += losses;
                let charged_before = read("pv_charged_raw", &pv_charged_raw, battery)?;
                write(
                    "pv_charged_raw",
                    &mut pv_charged_raw,
                    battery,
                    charged_before + (stored + losses),
                )?;
            }
            let mut spare_total = 0.0;
            for &left in spare.iter() {
                spare_total += left;
            }
            let pv_feed_in = if spare_total < remaining_surplus {
                spare_total
            } else {
                remaining_surplus
            };
            feed_in += pv_feed_in;
            for left in spare.iter_mut() {
                if inverters == 1 {
                    *left = py::max(*left - pv_feed_in, 0.0);
                } else if spare_total > 0.0 {
                    *left = py::max(*left - pv_feed_in * *left / spare_total, 0.0);
                }
            }
            // PV that neither charges nor passes the inverter is curtailed (a loss).
            let curtailed = py::max(remaining_surplus - pv_feed_in, 0.0);
            losses_inverter += curtailed;
        }

        // Batteries export to the grid (direct marketing, positive tariff).
        for inverter in 0..inverters {
            let battery = battery_of(i_fields_at, inverter)?;
            if battery < 0 || !direct_marketing || tariff.get(slot)? <= 0.0 {
                continue;
            }
            let battery = storage_index(battery);
            let export_factor = plan_export_at.get([battery, slot])?;
            if export_factor <= 0.0 || spare[inverter] <= 0.0 {
                continue;
            }
            // min(export_factor, 1.0) keeps a NaN level (the comparison with it is false).
            let export_factor = py::min(export_factor, 1.0);
            let remaining_dc = sto::remaining_discharge_energy_dc_wh(
                s_fields,
                s_tables,
                read("soc", soc, battery)?,
                read("discharged_raw", &discharged_raw, battery)?,
                battery,
                slot_h,
                scale,
                read("floor_wh", &floor_wh, battery)?,
            )?;
            let remaining_ac = remaining_dc
                * inv::dc_to_ac_efficiency_at(
                    i_fields,
                    curve_x,
                    curve_y,
                    inverter,
                    remaining_dc,
                    slot_h,
                    scale,
                )?;
            let rated_ac = rated_export_energy_ac_wh(
                s_fields,
                s_tables,
                i_fields,
                curve_x,
                curve_y,
                inverter,
                battery,
                export_factor,
                slot_h,
                scale,
            )?;
            // min() of four values: each next one replaces the result if it is less.
            let mut export_capacity = py::min(
                py::min(py::min(spare[inverter], remaining_ac), rated_ac),
                rated_export_limit_wh,
            );
            // The inverter does not draw battery energy for what the limit would curtail.
            // `<`: for an equal value either choice is the same capacity (and of two zeros
            // of different sign either makes discharge_to_ac return at once).
            if export_cap - feed_in < export_capacity {
                export_capacity = export_cap - feed_in;
            }
            let (delivered, losses) = discharge_to_ac(
                s_fields,
                s_tables,
                soc,
                &mut discharged_raw,
                &mut discharged_dc,
                i_fields,
                curve_x,
                curve_y,
                inverter,
                battery,
                export_capacity,
                1.0,
                slot_h,
                scale,
                read("floor_wh", &floor_wh, battery)?,
            )?;
            let delivered_before = read("discharged_ac", &discharged_ac, battery)?;
            write(
                "discharged_ac",
                &mut discharged_ac,
                battery,
                delivered_before + delivered,
            )?;
            spare[inverter] = py::max(spare[inverter] - delivered, 0.0);
            feed_in += delivered;
            losses_inverter += losses;
        }

        // Grid charging: its AC energy is load and import. The batteries that shave peaks
        // come last, as only they are cut to what is left of the limit.
        let mut standby_import = 0.0;
        if limited && generation == 0.0 {
            standby_import = idle_standby_of(
                i_fields_at,
                &grid_factor,
                &discharged_raw,
                slot_h,
                scale,
                -1,
            )?;
            standby_import = py::max(standby_import - feed_in, 0.0);
        }
        for last in [false, true] {
            for inverter in 0..inverters {
                let mut factor = grid_factor[inverter];
                if factor <= 0.0 {
                    continue;
                }
                // A positive level was only set for an inverter with a battery.
                let battery = storage_index(battery_of(i_fields_at, inverter)?);
                let cut = s_fields_at.get([battery, sto::F_PEAK_SHAVING])? != 0.0 && limited;
                if cut != last {
                    continue;
                }
                let points = py::njit_int(i_fields_at.get([inverter, inv::F_AC_TO_DC_POINTS])?);
                let mut headroom = f64::INFINITY;
                if cut {
                    // Cut the level before charging, so a lower one still counts as
                    // requested.
                    headroom = py::max(import_cap - standby_import - grid_import, 0.0);
                    let rated_wh =
                        i_fields_at.get([inverter, inv::F_MAX_POWER_W])? * slot_h * scale;
                    let dc_headroom = if points > 0 {
                        // Without a rated power the charging below counts with the last
                        // point of the curve (solve_ac_for_charge_dc_energy); so does the
                        // cut.
                        let headroom_load = if rated_wh > 0.0 {
                            headroom / rated_wh
                        } else {
                            f64::INFINITY
                        };
                        headroom
                            * inv::curve_efficiency_at(
                                curve_x,
                                curve_y,
                                inverter,
                                inv::AC_TO_DC,
                                usize::try_from(points).expect("checked to be positive"),
                                headroom_load,
                            )?
                    } else {
                        headroom * i_fields_at.get([inverter, inv::F_AC_TO_DC_EFFICIENCY])?
                    };
                    let mut level_wh =
                        s_fields_at.get([battery, sto::F_MAX_CHARGE_W])? * slot_h * scale;
                    if i_fields_at.get([inverter, inv::F_AC_LIMITS_TOTAL_CHARGE])? == 0.0 {
                        // The level counts for what PV charging left of the slot.
                        level_wh = py::min(level_wh, read("charge_cap", &charge_cap, battery)?)
                            - read("charged_raw", &charged_raw, battery)?;
                    }
                    if level_wh * factor > dc_headroom {
                        factor = njit::true_div(dc_headroom, level_wh)?;
                    }
                    if factor <= 0.0 {
                        continue;
                    }
                }
                let (stored, battery_losses) = if i_fields_at
                    .get([inverter, inv::F_AC_LIMITS_TOTAL_CHARGE])?
                    != 0.0
                {
                    sto::charge(
                        s_fields,
                        s_tables,
                        s_rates,
                        soc,
                        &mut charged_raw,
                        &mut charged_stored,
                        &charge_cap,
                        battery,
                        s_fields_at.get([battery, sto::F_MAX_CHARGE_W])? * slot_h * scale * factor,
                        0.0,
                        false,
                        slot_h,
                        scale,
                    )?
                } else {
                    sto::charge(
                        s_fields,
                        s_tables,
                        s_rates,
                        soc,
                        &mut charged_raw,
                        &mut charged_stored,
                        &charge_cap,
                        battery,
                        0.0,
                        factor,
                        true,
                        slot_h,
                        scale,
                    )?
                };
                let dc_energy = stored + battery_losses;
                let mut ac_energy = if points > 0 {
                    inv::solve_ac_for_charge_dc_energy(
                        curve_x,
                        curve_y,
                        inverter,
                        usize::try_from(points).expect("checked to be positive"),
                        dc_energy,
                        i_fields_at.get([inverter, inv::F_MAX_POWER_W])? * slot_h * scale,
                    )?
                } else {
                    njit::true_div(
                        dc_energy,
                        i_fields_at.get([inverter, inv::F_AC_TO_DC_EFFICIENCY])?,
                    )?
                };
                if headroom < ac_energy && ac_energy <= headroom * (1.0 + 1e-9) {
                    ac_energy = headroom; // no rounding residue above the limit
                }
                consumption += ac_energy;
                grid_import += ac_energy;
                slot_losses += battery_losses + (ac_energy - dc_energy);
                let charged_before = read("grid_charged_ac", &grid_charged_ac, battery)?;
                write(
                    "grid_charged_ac",
                    &mut grid_charged_ac,
                    battery,
                    charged_before + ac_energy,
                )?;
            }
        }

        // PV is pooled across inverters. At night, charge standby only on idle units.
        // Active converters already account for losses in their curves. Use actual
        // transfers, including clipped requests at a full battery.
        if generation == 0.0 {
            let mut standby_wh = 0.0;
            for inverter in 0..inverters {
                let battery = battery_of(i_fields_at, inverter)?;
                if battery < 0
                    || (read("grid_charged_ac", &grid_charged_ac, battery)? == 0.0
                        && read("discharged_raw", &discharged_raw, battery)? == 0.0)
                {
                    standby_wh +=
                        i_fields_at.get([inverter, inv::F_STANDBY_POWER_W])? * slot_h * scale;
                }
            }
            if standby_wh > 0.0 {
                // An exporting sibling can supply the auxiliary AC demand.
                let supplied = py::min(feed_in, standby_wh);
                feed_in -= supplied;
                grid_import += standby_wh - supplied;
                if limited && import_cap < grid_import && grid_import <= import_cap * (1.0 + 1e-9) {
                    grid_import = import_cap; // no rounding residue above the limit
                }
                consumption += standby_wh;
                losses_inverter += standby_wh;
            }
        }

        // Direct marketing: a negative tariff feeds nothing in.
        if direct_marketing && tariff.get(slot)? < 0.0 && feed_in > 0.0 {
            slot_losses += feed_in;
            feed_in = 0.0;
        }

        // The inverter curtails PV that exceeds the feed-in limit (a loss).
        let mut export_curtailed = 0.0;
        // `>`: a feed-in equal to the limit stays as it is, also its sign (+0.0 against a
        // limit of -0.0).
        if feed_in > export_cap {
            export_curtailed = feed_in - export_cap;
            feed_in = export_cap;
            slot_losses += export_curtailed;
        }

        let slot_total_losses = slot_losses + losses_inverter;
        let grid_cost = grid_import * price.get(slot)?;
        let mut lcos_cost = 0.0;
        for battery in 0..batteries {
            lcos_cost += read("discharged_dc", &discharged_dc, battery)?
                * s_fields_at.get([battery, sto::F_LCOS_PER_KWH])?
                / 1000.0;
        }
        let cost = grid_cost + lcos_cost;
        let revenue = feed_in * tariff.get(slot)?;

        // Energy balance of the slot: sources minus sinks, zero up to rounding.
        let mut sources = generation + grid_import;
        let sinks =
            base_and_appliance + vehicle_input + feed_in + (slot_total_losses - vehicle_loss);
        for battery in 0..batteries {
            sources += read("soc_before", &soc_before, battery)? - read("soc", soc, battery)?;
        }

        series.fill([SR_LOAD, index], consumption)?;
        series.fill([SR_FEED_IN, index], feed_in)?;
        series.fill([SR_IMPORT, index], grid_import)?;
        series.fill([SR_COST, index], cost)?;
        series.fill([SR_REVENUE, index], revenue)?;
        series.fill([SR_LOSSES, index], slot_total_losses)?;
        series.fill(
            [SR_APPLIANCE, index],
            if appliances > 0 {
                appliance_total[slot]
            } else {
                0.0
            },
        )?;
        let mut import_excess = 0.0;
        if !import_limit_w.is_nan() {
            import_excess = py::max(grid_import - import_limit_w * slot_h * scale, 0.0);
        }
        series.fill([SR_IMPORT_EXCESS, index], import_excess)?;
        series.fill([SR_EXPORT_CURTAILED, index], export_curtailed)?;
        series.fill([SR_BALANCE_RESIDUAL, index], sources - sinks)?;
        series.fill([SR_VEHICLE_LOSS, index], vehicle_loss)?;
        for storage in 0..storages {
            device.fill([storage, DV_CHARGE_RAW, index], charged_raw[storage])?;
            device.fill([storage, DV_CHARGE_STORED, index], charged_stored[storage])?;
            device.fill([storage, DV_DISCHARGE_RAW, index], discharged_raw[storage])?;
            device.fill([storage, DV_DISCHARGE_DC, index], discharged_dc[storage])?;
            device.fill([storage, DV_DISCHARGE_AC, index], discharged_ac[storage])?;
            device.fill([storage, DV_PV_CHARGE_RAW, index], pv_charged_raw[storage])?;
            device.fill(
                [storage, DV_GRID_CHARGE_AC, index],
                grid_charged_ac[storage],
            )?;
        }

        total_cost += cost;
        total_revenue += revenue;
        total_losses += slot_total_losses;
        total_import_excess += import_excess;
        total_export_curtailed += export_curtailed;
    }

    totals.fill(TO_COST, total_cost)?;
    totals.fill(TO_REVENUE, total_revenue)?;
    totals.fill(TO_BALANCE, total_cost - total_revenue)?;
    totals.fill(TO_LOSSES, total_losses)?;
    totals.fill(TO_IMPORT_EXCESS, total_import_excess)?;
    totals.fill(TO_EXPORT_CURTAILED, total_export_curtailed)?;
    Ok(())
}

/// Simulates many plans from slot 0 and writes only their totals `(plans, N_TOTALS)`.
///
/// Port of `core.py:run_batch`, compiled code.
///
/// - `soc_start`: state of charge per storage at slot 0 \[Wh\]; every plan starts from it.
/// - `inputs`: what is given, see [`KernelInputs`].
/// - `plans`: what is decided, see [`BatchPlanArrays`]; the number of plans is the length
///   of `plans_grid_charge`.
/// - `totals`: result `(plans, N_TOTALS)`. The totals of a plan are written to
///   `totals[plan]`, the row of that plan whatever its width: of a wider row the first six
///   values, and into a narrower one the six values from its start on, over the rows that
///   follow.
///
/// # Errors
///
/// Like [`run_plan`]; the totals of the plans before are written. [`Error::Undefined`]
/// also for a `totals` with fewer rows than plans or with rows so narrow that the last
/// plan's values end outside it, and for a `soc_start` with fewer values than storages.
///
/// The dimensions of every array are checked before a plan is looked at and before
/// `soc_start` is read, as numba compiles the function before it runs: a batch without
/// plans raises `TypingError` for an array of a wrong number of dimensions too. Every
/// array needs its dimensions, except three (measured, see [`eos_numeric::unchecked`]):
/// `totals` can have more than two, and each total is then written to every element of its
/// part of the row; `plans_pv_charge` can have more than three and `s_available` more than
/// two, and a part of one element counts as that element (of none or of several, the
/// `ValueError` of numpy for the truth value of an array).
///
/// `ValueError` of numba ("array is too big; ...") if the results of one plan,
/// `(storages, N_DEVICE, slots)`, have more elements or bytes than `i64::MAX`, which only
/// storage fields without a column can ask for. [`Error::Undefined`] for more than 2^35
/// bytes, see [`Error::Undefined`].
pub fn run_batch(
    soc_start: &[f64],
    inputs: &KernelInputs<'_>,
    plans: &BatchPlanArrays<'_>,
    totals: &mut NdArray<f64>,
) -> Result<(), Error> {
    // What numba checks when it compiles the function for these arguments.
    check_inputs(inputs)?;
    let plans = BatchViews::of(plans)?;
    let mut totals: LeadingMut<'_, f64, 2> = LeadingMut::of("totals", totals)?;
    compiled_ints(&[inputs.batteries])?;
    let soc_start = Unchecked::slice("soc_start", soc_start);
    let count = plans.grid_charge.shape()[0];
    let slots = inputs.pv.len();
    let storages = inputs.s_fields.shape()[0];
    // np.empty: every element is written before it is read.
    let mut series = NdArray::try_filled_compiled(&[N_SERIES, slots], 0.0)?;
    let mut device = NdArray::try_filled_compiled(&[storages, N_DEVICE, slots], 0.0)?;
    let mut soc = zeros(storages)?;
    for plan in 0..count {
        for (storage, value) in soc.iter_mut().enumerate() {
            *value = soc_start.get(storage)?;
        }
        run_plan_into(
            0,
            &mut soc,
            inputs,
            &plans.plan(plan),
            &mut series,
            &mut device,
            totals.sub_mut(plan),
            None,
            f64::INFINITY,
        )?;
    }
    Ok(())
}

/// Checks the number of dimensions of the plan arrays of a batch, as numba does when it
/// compiles [`run_batch`] or another function that hands `plans_x[plan]` to `run_plan`:
/// three for each, three or more for the PV charge permissions (see [`run_batch`]).
///
/// # Errors
///
/// `TypingError` for the first array of another number of dimensions.
pub fn check_batch(plans: &BatchPlanArrays<'_>) -> Result<(), Error> {
    BatchViews::of(plans).map(|_| ())
}

/// Simulates plan `plan` of a batch from slot 0 like [`run_plan`], with the arrays as
/// compiled code hands them over: `plans_x[plan]` without a check, PV charge permissions of
/// more dimensions as in [`run_batch`]. For a function of another module that calls
/// `run_plan` with the plans of a batch, as `objective.py:evaluate_plans` does.
///
/// # Errors
///
/// Like [`run_plan`], and `TypingError` as [`check_batch`] returns it.
pub fn run_batch_plan(
    soc: &mut [f64],
    inputs: &KernelInputs<'_>,
    plans: &BatchPlanArrays<'_>,
    plan: usize,
    series: &mut NdArray<f64>,
    device: &mut NdArray<f64>,
    totals: &mut [f64],
) -> Result<(), Error> {
    run_plan_into(
        0,
        soc,
        inputs,
        &BatchViews::of(plans)?.plan(plan),
        series,
        device,
        LeadingMut::slice("totals", totals),
        None,
        f64::INFINITY,
    )
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn scratch_has_exact_length_and_stays_inline_for_small_simulations() {
        for size in [0, 1, 8, 9, 96] {
            let mut values = zeros(size).unwrap();
            assert_eq!(matches!(values, Scratch::Inline { .. }), size <= 8);
            assert_eq!(&*values, vec![0.0; size]);
            values.fill(1.0);
            assert_eq!(&*values, vec![1.0; size]);
        }
    }
}
