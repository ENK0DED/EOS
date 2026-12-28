//! Objective of a plan: the cost balance plus everything an algorithm must be steered by.
//!
//! Port of `akkudoktoreos/optimization/objective.py`.
//!
//! The simulation (`eos-kernel`) reports what a plan does. The objective turns that into
//! one number in EUR, lower is better, split into named parts ([`ObjectiveBreakdown`]):
//! the balance of the horizon, the credit for the energy left in the batteries, the
//! penalties of missed vehicle targets, full charges and reserves, of grid charging that
//! cannot earn back its losses and of import above the grid limit, the comfort and
//! protection penalties of the thermal devices and the end value of their heat.
//!
//! [`Objective`] is built once per planning (the terminal value curve is expensive);
//! evaluating a plan is cheap, for one plan, a batch of plans, and a partial run from a
//! slot. The functions the reference compiles ([`objective_parts`], [`evaluate_plans`],
//! ...) index their arrays without a check, see [`eos_numeric::unchecked`].

use eos_kernel::core::{
    self, BatchPlanArrays, C_FIRST_SLOT_FRACTION, C_SLOT_H, DV_SOC_PCT, KernelInputs, N_DEVICE,
    N_SERIES, N_TOTALS, TO_BALANCE, TO_IMPORT_EXCESS,
};
use eos_kernel::simulate::{
    self, ThermalResult, initial_state, kernel_arguments, plan_arrays, shared_thermal_load,
    simulate_thermal,
};
use eos_kernel::{Plan, PlanningProblem, SimulationResult};
use eos_models::error::compiled_ints;
use eos_models::inverter::{InverterParams, reference_dc_to_ac_efficiency};
use eos_models::storage::StorageParams;
use eos_models::thermal::{ThermalParams, base_electric_w, thermal_electric_wh};
use eos_numeric::unchecked::{LeadingMut, Unchecked, UncheckedMut};
use eos_numeric::{NdArray, View2, njit, np, py};

use crate::Error;
use crate::error::{numpy_index, tuple_item};
use crate::reserve::ReserveTargets;
use crate::tailvalue::{TailCurveArgs, build_tail_value_curve};
use crate::terminalvalue::{
    ContinuationArgs, ValueCurve, build_continuation_curve, combine_batteries, highest_soc_wh,
    interpolate, trailing_window,
};

/// The default price of exceeding the import limit \[EUR/kWh\]. It has to exceed any gain
/// from price arbitrage so that the limit behaves as a hard one.
pub const DEFAULT_IMPORT_LIMIT_PENALTY_EUR_PER_KWH: f64 = 10.0;

/// Part of the objective in the compiled result array: the balance.
pub const P_BALANCE: usize = 0;
/// Part: the terminal value credit.
pub const P_TERMINAL: usize = 1;
/// Part: the vehicle target penalty.
pub const P_VEHICLE: usize = 2;
/// Part: the full charge penalty.
pub const P_FULL_CHARGE: usize = 3;
/// Part: the break-even penalty.
pub const P_BREAK_EVEN: usize = 4;
/// Part: the import limit penalty.
pub const P_IMPORT_LIMIT: usize = 5;
/// Part: the total.
pub const P_TOTAL: usize = 6;
/// Part: the value of the energy stored in the vehicles.
pub const P_VEHICLE_VALUE: usize = 7;
/// Part: the reserve penalty.
pub const P_RESERVE: usize = 8;
/// Number of parts.
pub const N_PARTS: usize = 9;

/// Price of one Kelvin hour outside of the comfort band \[EUR/Kh\].
pub const DEFAULT_COMFORT_EUR_PER_KH: f64 = 100.0;
/// Price of one Kelvin hour below the protection minimum \[EUR/Kh\].
pub const DEFAULT_PROTECTION_EUR_PER_KH: f64 = 1000.0;

/// Column of the per-battery array: lower stored-energy limit \[Wh\].
pub const B_MIN_SOC_WH: usize = 0;
/// Column: discharging efficiency.
pub const B_DISCHARGING_EFFICIENCY: usize = 1;
/// Column: reference DC to AC efficiency of the inverter.
pub const B_REFERENCE_EFFICIENCY: usize = 2;
/// Column: AC to DC efficiency of the inverter.
pub const B_AC_TO_DC: usize = 3;
/// Column: charging efficiency.
pub const B_CHARGING_EFFICIENCY: usize = 4;
/// Column: maximum charge power \[W\].
pub const B_MAX_CHARGE_W: usize = 5;
/// Column: storage cost \[EUR/Wh\].
pub const B_LCOS_PER_WH: usize = 6;
/// Column: 1.0 where the break-even penalty applies.
pub const B_BREAK_EVEN_ACTIVE: usize = 7;
/// Column: full charge target \[%\], NaN without one.
pub const B_FULL_TARGET: usize = 8;
/// Column: full charge deadline slot.
pub const B_FULL_DEADLINE: usize = 9;
/// Column: capacity \[Wh\].
pub const B_CAPACITY_WH: usize = 10;
/// Column: consecutive slots the full charge has to be held.
pub const B_FULL_WINDOW: usize = 11;
/// Number of battery columns.
pub const N_BATTERY_COLUMNS: usize = 12;

/// Column of the per-vehicle array: 1.0 for an active target.
pub const V_ACTIVE: usize = 0;
/// Column: target \[%\].
pub const V_TARGET: usize = 1;
/// Column: deadline slot, -1 for the end of the horizon.
pub const V_DEADLINE: usize = 2;
/// Column: capacity \[Wh\].
pub const V_CAPACITY_WH: usize = 3;
/// Number of vehicle columns.
pub const N_VEHICLE_COLUMNS: usize = 4;

/// Column of a value segment of a vehicle: lower stored energy \[Wh\].
pub const VS_LOWER_WH: usize = 0;
/// Column: upper stored energy \[Wh\].
pub const VS_UPPER_WH: usize = 1;
/// Column: value \[EUR/Wh\].
pub const VS_EUR_PER_WH: usize = 2;
/// Number of segment columns.
pub const N_VALUE_COLUMNS: usize = 3;

/// How the energy left in the batteries is valued.
///
/// Port of the frozen dataclass `objective.py:TerminalValueSettings`;
/// [`TerminalValueSettings::default`] has its defaults. `==` compares every field but the
/// two appliance estimates, which the reference marks `compare=False`.
#[derive(Debug, Clone)]
pub struct TerminalValueSettings {
    /// `"FIXED"`: `fixed_price_per_wh` for each usable AC Wh. `"AUTO"`: concave curve
    /// from the trailing window, refined by the lookahead. The reference types it as a
    /// `Literal` it does not check: every other string acts as `"FIXED"`.
    pub mode: String,
    /// Price of stored energy \[EUR/Wh\] (fixed mode and fallback).
    pub fixed_price_per_wh: f64,
    /// Refine the concave curve by the lookahead over the tail of the problem.
    pub lookahead: bool,
    /// Length of the trailing window of the concave curve.
    pub window_slots: i64,
    /// Grid charge levels the lookahead may choose; empty for no grid charging.
    pub tail_charge_rates: Vec<f64>,
    /// Ceiling of the local discharge in the lookahead, as factor of the rated discharge
    /// power.
    pub tail_discharge_limit: f64,
    /// Battery export levels the lookahead may choose.
    pub tail_export_rates: Vec<f64>,
    /// Expected recurring appliance load aligned with the trailing window \[Wh\].
    pub appliance_estimate_window_wh: Option<Vec<f64>>,
    /// Expected recurring appliance load of the tail \[Wh\].
    pub appliance_estimate_tail_wh: Option<Vec<f64>>,
    /// Whether the pooled battery may idle without PV charging.
    pub tail_pv_charge_switchable: bool,
}

impl PartialEq for TerminalValueSettings {
    fn eq(&self, other: &Self) -> bool {
        // Destructured, so that a new field must be placed here.
        let Self {
            mode,
            fixed_price_per_wh,
            lookahead,
            window_slots,
            tail_charge_rates,
            tail_discharge_limit,
            tail_export_rates,
            appliance_estimate_window_wh: _,
            appliance_estimate_tail_wh: _,
            tail_pv_charge_switchable,
        } = self;
        *mode == other.mode
            && *fixed_price_per_wh == other.fixed_price_per_wh
            && *lookahead == other.lookahead
            && *window_slots == other.window_slots
            && *tail_charge_rates == other.tail_charge_rates
            && *tail_discharge_limit == other.tail_discharge_limit
            && *tail_export_rates == other.tail_export_rates
            && *tail_pv_charge_switchable == other.tail_pv_charge_switchable
    }
}

impl Default for TerminalValueSettings {
    fn default() -> Self {
        Self {
            mode: "FIXED".to_owned(),
            fixed_price_per_wh: 0.0,
            lookahead: false,
            window_slots: 96,
            tail_charge_rates: vec![1.0],
            tail_discharge_limit: 1.0,
            tail_export_rates: vec![1.0],
            appliance_estimate_window_wh: None,
            appliance_estimate_tail_wh: None,
            tail_pv_charge_switchable: true,
        }
    }
}

/// Prices of the thermal devices.
///
/// Port of the frozen dataclass `objective.py:ThermalObjectiveSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct ThermalObjectiveSettings {
    /// Price of a Kelvin hour outside the comfort band \[EUR/Kh\].
    pub comfort_eur_per_kh: f64,
    /// Price of a Kelvin hour below the protection minimum, in addition \[EUR/Kh\].
    pub protection_eur_per_kh: f64,
    /// Factor of the end value of the heat; 0 switches it off.
    pub terminal_scale: f64,
}

impl Default for ThermalObjectiveSettings {
    fn default() -> Self {
        Self {
            comfort_eur_per_kh: DEFAULT_COMFORT_EUR_PER_KH,
            protection_eur_per_kh: DEFAULT_PROTECTION_EUR_PER_KH,
            terminal_scale: 1.0,
        }
    }
}

/// Charge target of a vehicle.
///
/// Port of the frozen dataclass `objective.py:VehicleTarget`.
#[derive(Debug, Clone, PartialEq)]
pub struct VehicleTarget {
    /// State of charge to reach \[%\].
    pub target_soc_pct: f64,
    /// Slot at whose start the target is checked, `None` for the end of the horizon.
    pub deadline_slot: Option<i64>,
    /// Value of the energy stored above the target: `(state of charge [%], value [EUR per
    /// stored kWh])` steps.
    pub value_steps: Vec<(f64, f64)>,
}

impl VehicleTarget {
    /// Returns the target with the defaults: no deadline, no value steps.
    #[must_use]
    pub fn new(target_soc_pct: f64) -> Self {
        Self {
            target_soc_pct,
            deadline_slot: None,
            value_steps: Vec::new(),
        }
    }
}

/// Periodic full charge of a battery: reach `target_soc_pct` before the deadline.
///
/// Port of the frozen dataclass `objective.py:FullChargeTarget`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FullChargeTarget {
    /// State of charge to reach \[%\].
    pub target_soc_pct: f64,
    /// Slot at whose start the full charge has to have happened.
    pub deadline_slot: i64,
    /// Consecutive slots the battery has to stay at the target (Python default 0).
    pub hold_slots: i64,
}

impl FullChargeTarget {
    /// Returns the target with the default: no hold window.
    #[must_use]
    pub fn new(target_soc_pct: f64, deadline_slot: i64) -> Self {
        Self {
            target_soc_pct,
            deadline_slot,
            hold_slots: 0,
        }
    }
}

/// Weights and targets of the objective.
///
/// Port of the frozen dataclass `objective.py:ObjectiveSettings`;
/// [`ObjectiveSettings::default`] has its defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct ObjectiveSettings {
    /// Valuation of the energy left in the batteries.
    pub terminal_value: TerminalValueSettings,
    /// One target (or `None`) per vehicle, or none at all.
    pub vehicle_targets: Vec<Option<VehicleTarget>>,
    /// One target (or `None`) per battery, or none at all.
    pub full_charge_targets: Vec<Option<FullChargeTarget>>,
    /// One reserve (or `None`) per battery, or none at all; only `required_percent`
    /// counts here.
    pub reserve_targets: Vec<Option<ReserveTargets>>,
    /// Price of one percent point of missed vehicle target.
    pub vehicle_miss_eur_per_pct: f64,
    /// Price of one percent point of missed full charge.
    pub full_charge_miss_eur_per_pct: f64,
    /// Price of one percent point below the reserve for one hour.
    pub reserve_miss_eur_per_pct_h: f64,
    /// Multiplier of the break-even penalty; 0 switches it off.
    pub ac_break_even_factor: f64,
    /// Price of import above the grid connection limit \[EUR/kWh\].
    pub import_limit_eur_per_kwh: f64,
    /// Prices of the thermal devices.
    pub thermal: ThermalObjectiveSettings,
}

impl Default for ObjectiveSettings {
    fn default() -> Self {
        Self {
            terminal_value: TerminalValueSettings::default(),
            vehicle_targets: Vec::new(),
            full_charge_targets: Vec::new(),
            reserve_targets: Vec::new(),
            vehicle_miss_eur_per_pct: 10.0,
            full_charge_miss_eur_per_pct: 10.0,
            reserve_miss_eur_per_pct_h: 10.0,
            ac_break_even_factor: 1.0,
            import_limit_eur_per_kwh: DEFAULT_IMPORT_LIMIT_PENALTY_EUR_PER_KWH,
            thermal: ThermalObjectiveSettings::default(),
        }
    }
}

/// The parts of the objective of one plan \[EUR\]; `total_eur` is the sum to minimize.
///
/// Port of the frozen dataclass `objective.py:ObjectiveBreakdown`.
#[derive(Debug, Clone, Copy, PartialEq)]
#[allow(missing_docs, reason = "the parts of the module description")]
pub struct ObjectiveBreakdown {
    pub balance_eur: f64,
    pub terminal_value_eur: f64,
    pub vehicle_target_penalty_eur: f64,
    pub full_charge_penalty_eur: f64,
    pub ac_break_even_penalty_eur: f64,
    pub import_limit_penalty_eur: f64,
    pub total_eur: f64,
    pub comfort_penalty_eur: f64,
    pub protection_penalty_eur: f64,
    pub heat_terminal_eur: f64,
    pub vehicle_value_eur: f64,
    pub reserve_penalty_eur: f64,
}

impl ObjectiveBreakdown {
    /// Returns the breakdown of the seven required parts, the others 0 (their defaults).
    #[must_use]
    pub fn new(parts: [f64; 7]) -> Self {
        let [balance, terminal, vehicle, full, break_even, limit, total] = parts;
        Self {
            balance_eur: balance,
            terminal_value_eur: terminal,
            vehicle_target_penalty_eur: vehicle,
            full_charge_penalty_eur: full,
            ac_break_even_penalty_eur: break_even,
            import_limit_penalty_eur: limit,
            total_eur: total,
            comfort_penalty_eur: 0.0,
            protection_penalty_eur: 0.0,
            heat_terminal_eur: 0.0,
            vehicle_value_eur: 0.0,
            reserve_penalty_eur: 0.0,
        }
    }
}

/// The parts of the objective of many plans; each has one entry per plan.
///
/// Port of the dataclass `objective.py:ObjectiveBatch`.
#[derive(Debug, Clone, PartialEq)]
#[allow(missing_docs, reason = "the parts of ObjectiveBreakdown, per plan")]
pub struct ObjectiveBatch {
    pub balance_eur: Vec<f64>,
    pub terminal_value_eur: Vec<f64>,
    pub vehicle_target_penalty_eur: Vec<f64>,
    pub full_charge_penalty_eur: Vec<f64>,
    pub ac_break_even_penalty_eur: Vec<f64>,
    pub import_limit_penalty_eur: Vec<f64>,
    pub total_eur: Vec<f64>,
    pub comfort_penalty_eur: Vec<f64>,
    pub protection_penalty_eur: Vec<f64>,
    pub heat_terminal_eur: Vec<f64>,
    pub vehicle_value_eur: Vec<f64>,
    pub reserve_penalty_eur: Vec<f64>,
}

impl ObjectiveBatch {
    /// Returns the batch of the seven required parts, the others empty (their defaults).
    #[must_use]
    pub fn new(parts: [Vec<f64>; 7]) -> Self {
        let [balance, terminal, vehicle, full, break_even, limit, total] = parts;
        Self {
            balance_eur: balance,
            terminal_value_eur: terminal,
            vehicle_target_penalty_eur: vehicle,
            full_charge_penalty_eur: full,
            ac_break_even_penalty_eur: break_even,
            import_limit_penalty_eur: limit,
            total_eur: total,
            comfort_penalty_eur: Vec::new(),
            protection_penalty_eur: Vec::new(),
            heat_terminal_eur: Vec::new(),
            vehicle_value_eur: Vec::new(),
            reserve_penalty_eur: Vec::new(),
        }
    }
}

/// Returns an int argument of compiled code as the signed int it calculates with.
fn signed(value: usize) -> i64 {
    eos_models::error::signed(value)
}

/// Returns the value of the energy stored in a vehicle \[EUR\].
///
/// Port of `objective.py:stored_energy_value`, compiled code. `segments` holds
/// `(segments, N_VALUE_COLUMNS)` ranges of stored energy with their value.
///
/// # Errors
///
/// `TypingError` if `segments` does not have two dimensions; see
/// [`eos_numeric::unchecked`] for fewer columns.
pub fn stored_energy_value(segments: &NdArray<f64>, energy_wh: f64) -> Result<f64, Error> {
    stored_energy_value_in(Unchecked::of("segments", segments)?, energy_wh)
}

/// [`stored_energy_value`] of a view: `stored_energy_value(a[i], energy_wh)` of compiled
/// code, where `a[i]` is a part of an array of three dimensions read without a check.
///
/// # Errors
///
/// [`eos_models::Error::Undefined`] for a segment outside the memory of the array.
pub fn stored_energy_value_in(
    segments: Unchecked<'_, f64, 2>,
    energy_wh: f64,
) -> Result<f64, Error> {
    let mut value = 0.0;
    for segment in 0..segments.shape()[0] {
        let upper = py::min(energy_wh, segments.get((segment, VS_UPPER_WH))?);
        let lower = segments.get((segment, VS_LOWER_WH))?;
        if upper > lower {
            value += (upper - lower) * segments.get((segment, VS_EUR_PER_WH))?;
        }
    }
    Ok(value)
}

/// Returns the value steps of a vehicle as segments of stored energy, see
/// [`VehicleTarget`]; shape `(segments, N_VALUE_COLUMNS)`.
///
/// Port of `objective.py:value_segments`. No rows if the steps are not active: charging
/// cannot earn any value then.
#[must_use]
pub fn value_segments(target: Option<&VehicleTarget>, vehicle: &StorageParams) -> NdArray<f64> {
    let mut segments: Vec<[f64; 3]> = Vec::new();
    if let Some(target) = target {
        let floor = py::max(vehicle.initial_soc_pct, target.target_soc_pct);
        let mut lower = target.target_soc_pct;
        for &(soc_pct, eur_per_kwh) in &target.value_steps {
            let upper = py::min(soc_pct, vehicle.max_soc_pct);
            if upper > lower && eur_per_kwh > 0.0 {
                segments.push([
                    lower / 100.0 * vehicle.capacity_wh,
                    upper / 100.0 * vehicle.capacity_wh,
                    eur_per_kwh / 1000.0,
                ]);
            }
            lower = py::max(lower, upper);
        }
        if segments
            .last()
            .is_none_or(|last| last[VS_UPPER_WH] <= floor / 100.0 * vehicle.capacity_wh)
        {
            segments.clear();
        }
    }
    let rows = segments.len();
    NdArray::from_vec(&[rows, N_VALUE_COLUMNS], segments.concat()).expect("rows of three")
}

/// Returns the penalty of one room temperature held for `hours` \[EUR\].
///
/// Port of `objective.py:comfort_slot_cost`, compiled code. Below `low` or above `high`
/// the comfort price applies per Kelvin hour; below `protection` the protection price
/// applies in addition.
#[must_use]
pub fn comfort_slot_cost(
    room: f64,
    low: f64,
    high: f64,
    protection: f64,
    hours: f64,
    comfort_price: f64,
    protection_price: f64,
) -> f64 {
    let mut cost = 0.0;
    if room < low {
        cost += (low - room) * hours * comfort_price;
    }
    if room > high {
        cost += (room - high) * hours * comfort_price;
    }
    if room < protection {
        cost += (protection - room) * hours * protection_price;
    }
    cost
}

/// Returns the penalty of a room temperature trajectory \[EUR\].
///
/// Port of `objective.py:thermal_comfort_cost`, compiled code. The temperature at the
/// start of slot `j` (row `j - start_slot`, column 0) is held against the bounds of slot
/// `j` (the last slot's behind the bands) for the hours of the slot before.
///
/// # Errors
///
/// `TypingError` if `temperatures` does not have two dimensions, `OverflowError` for a
/// start slot above `i64::MAX`; see [`eos_numeric::unchecked`] for reads outside the
/// arrays (no bands read at position -1, counted from the end).
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn thermal_comfort_cost(
    temperatures: &NdArray<f64>,
    start_slot: usize,
    comfort_min: &[f64],
    comfort_max: &[f64],
    protection_min: &[f64],
    hours: &[f64],
    comfort_price: f64,
    protection_price: f64,
) -> Result<f64, Error> {
    let temperatures: Unchecked<'_, f64, 2> = Unchecked::of("temperatures", temperatures)?;
    compiled_ints(&[start_slot])?;
    let start_slot = signed(start_slot);
    let comfort_min_view = Unchecked::slice("comfort_min", comfort_min);
    let comfort_max = Unchecked::slice("comfort_max", comfort_max);
    let protection_min = Unchecked::slice("protection_min", protection_min);
    let hours = Unchecked::slice("hours", hours);
    let slots = signed(comfort_min.len());
    let mut total = 0.0;
    for index in 1..temperatures.shape()[0] {
        let index = signed(index);
        let slot = start_slot.wrapping_add(index);
        let band = if slot < slots { slot } else { slots - 1 };
        total += comfort_slot_cost(
            temperatures.get((index, 0_i64))?,
            comfort_min_view.get(band)?,
            comfort_max.get(band)?,
            protection_min.get(band)?,
            hours.get(start_slot.wrapping_add(index).wrapping_sub(1))?,
            comfort_price,
            protection_price,
        );
    }
    Ok(total)
}

/// Returns the end value penalty of a final state: the heat below the reference, priced
/// \[EUR\].
///
/// Port of `objective.py:heat_shortfall_eur`, compiled code.
///
/// # Errors
///
/// See [`eos_numeric::unchecked`] for a reference or capacities shorter than the
/// temperatures.
pub fn heat_shortfall_eur(
    temperature: &[f64],
    reference: &[f64],
    capacity_wh_per_k: &[f64],
    value_per_wh: f64,
) -> Result<f64, Error> {
    let reference = Unchecked::slice("reference", reference);
    let capacity = Unchecked::slice("capacity_wh_per_k", capacity_wh_per_k);
    let mut missing = 0.0;
    for (state, &value) in temperature.iter().enumerate() {
        let wanted = reference.get(state)?;
        if value < wanted {
            missing += (wanted - value) * capacity.get(state)?;
        }
    }
    Ok(missing * value_per_wh)
}

/// Returns the value of one Wh of stored heat at the end of the horizon \[EUR/Wh
/// thermal\].
///
/// Port of `objective.py:heat_value_per_wh`. Mean import price (tail forecast if present,
/// else the horizon) divided by the mean coefficient of performance of the last 24 hours
/// of the horizon, times `scale`. 0 where the reference state needs no heat or no slot can
/// run, and never negative (but NaN for a problem without slots).
///
/// # Errors
///
/// What [`ThermalParams::heat_range_w`] and [`base_electric_w`] return, and the
/// `OverflowError` of `round` for a slot duration so short that 24 hours are infinitely
/// many slots.
pub fn heat_value_per_wh(
    unit: &ThermalParams,
    problem: &PlanningProblem,
    scale: f64,
) -> Result<f64, Error> {
    if scale == 0.0 || unit.reference_heat_w() <= 0.0 {
        return Ok(0.0);
    }
    let prices = if problem.tail_import_price_per_wh.is_empty() {
        &problem.import_price_per_wh
    } else {
        &problem.tail_import_price_per_wh
    };
    // `max(unit.slots - int(round(24.0 / slot_duration_h)), 0)` of Python ints: a quotient
    // beyond 64 bits is a count of slots no horizon has.
    let slots = signed(unit.slots());
    let quotient = 24.0 / problem.slot_duration_h;
    let last = match py::round(quotient) {
        Some(per_day) => py::max(slots.saturating_sub(per_day), 0),
        None if quotient.is_nan() => {
            return Err(Error::value("cannot convert float NaN to integer"));
        }
        None if quotient.is_infinite() => {
            return Err(Error::Model(eos_models::Error::Overflow(
                "cannot convert float infinity to integer".to_owned(),
            )));
        }
        // From slot 0 on; below -2^63 from behind the last slot (no slot).
        None if quotient > 0.0 => 0,
        None => slots,
    };
    let mut cops = Vec::new();
    for slot in usize::try_from(last).expect("not negative")..unit.slots() {
        let Some((low, high)) = unit.heat_range_w(slot)? else {
            continue;
        };
        let middle = 0.5 * (low + high);
        let electric = base_electric_w(
            unit.operating_heat_w(),
            unit.operating_electric_w(),
            unit.operating_count(),
            slot,
            middle,
        )?;
        if electric > 0.0 {
            cops.push(middle / electric);
        }
    }
    if cops.is_empty() {
        return Ok(0.0);
    }
    Ok(py::max(scale * np::mean(prices) / np::mean(&cops), 0.0))
}

/// Returns the electric power a thermal device is expected to draw in every slot \[W\].
///
/// Port of `objective.py:expected_slot_electric_w`. The device is taken to deliver `heat_w`
/// (one value per slot), at most the highest heat of the slot, plus the power it draws at
/// all times. Where it must not run, only the latter remains. The run share before a slot
/// is taken as 1: the energy of single starts does not count.
///
/// # Errors
///
/// numpy's `IndexError` for fewer heat values than slots (at the first slot that may run
/// and has none), and what [`thermal_electric_wh`] returns.
pub fn expected_slot_electric_w(unit: &ThermalParams, heat_w: &[f64]) -> Result<Vec<f64>, Error> {
    let data = unit.arrays();
    let mut powers = unit.fixed_power_w().to_vec();
    for slot in 0..unit.slots() {
        let Some((_, highest)) = unit.heat_range_w(slot)? else {
            continue;
        };
        let wanted = heat_w[numpy_index(slot, heat_w.len())?];
        let heat = py::min(py::max(wanted, 0.0), highest);
        let (energy_wh, _) = thermal_electric_wh(&data, slot, heat, 1.0)?;
        // A numpy float divides: no error for a slot without duration.
        powers[slot] = energy_wh / unit.slot_hours()[slot];
    }
    Ok(powers)
}

/// Returns the electric power a thermal device is expected to draw after the horizon \[W\].
///
/// Port of `objective.py:expected_electric_w`. There is no outdoor temperature forecast for
/// the time after the horizon. The device is taken to deliver `expected_heat_w` at the
/// efficiency of the last 24 hours of the horizon, plus the power it draws at all times.
/// Without a slot that may run in those hours it is the mean of the power drawn at all
/// times (NaN without slots).
///
/// # Errors
///
/// What [`expected_slot_electric_w`] returns.
pub fn expected_electric_w(unit: &ThermalParams) -> Result<f64, Error> {
    let slots = unit.slots();
    // `np.cumsum(unit.slot_hours[::-1])[::-1]`: the hours from each slot to the end.
    let mut hours = vec![0.0; slots];
    let mut total = 0.0;
    for slot in (0..slots).rev() {
        total += unit.slot_hours()[slot];
        hours[slot] = total;
    }
    let slot_powers = expected_slot_electric_w(unit, &vec![unit.expected_heat_w(); slots])?;
    let mut powers = Vec::new();
    for slot in 0..slots {
        if hours[slot] <= 24.0 + 1e-9 && unit.heat_range_w(slot)?.is_some() {
            powers.push(slot_powers[slot]);
        }
    }
    if powers.is_empty() {
        return Ok(np::mean(unit.fixed_power_w()));
    }
    Ok(np::mean(&powers))
}

/// Returns per slot the best future price whose load the stored energy does not cover.
///
/// Port of `objective.py:best_uncovered_prices`, compiled code. Energy already in the
/// battery covers the most expensive future hours first (a stable sort by price);
/// the first hour that is not fully covered defines the best price a new grid charge can
/// earn. 0 where every future hour is covered and for the last slot.
///
/// # Errors
///
/// See [`eos_numeric::unchecked`] for loads shorter than the prices.
pub fn best_uncovered_prices(
    prices: &[f64],
    loads: &[f64],
    free_ac_wh: f64,
) -> Result<Vec<f64>, Error> {
    let loads = Unchecked::slice("loads", loads);
    let count = prices.len();
    let mut best = vec![0.0; count];
    for hour in 0..count {
        if hour + 1 >= count {
            continue;
        }
        let negated: Vec<f64> = prices[hour + 1..count].iter().map(|&p| -p).collect();
        let order = np::argsort_stable(&negated);
        let mut remaining = free_ac_wh;
        for position in order {
            let future = hour + 1 + position;
            let load = loads.get(future)?;
            if remaining >= load {
                remaining -= load;
            } else {
                best[hour] = prices[future];
                break;
            }
        }
    }
    Ok(best)
}

/// Returns the break-even penalty of grid charging at level 1.0 in one slot \[EUR\].
///
/// Port of `objective.py:break_even_unit_cost`, compiled code. AC energy of the slot
/// times the gap between the price at which the stored energy breaks even and the best
/// future price not already covered, times the factor; 0 where the slot cannot be
/// penalised.
///
/// # Errors
///
/// `ZeroDivisionError("division by zero")` for a reference efficiency of 0 behind a
/// round trip that is not 0 or below (NaN); `TypingError` if `battery_columns` does not
/// have two dimensions; see [`eos_numeric::unchecked`] for a battery outside the array.
pub fn break_even_unit_cost(
    battery_columns: &NdArray<f64>,
    battery: usize,
    charge_price: f64,
    best_uncovered: f64,
    slot_hours: f64,
    break_even_factor: f64,
) -> Result<f64, Error> {
    let columns = Unchecked::of("battery_columns", battery_columns)?;
    compiled_ints(&[battery])?;
    break_even_unit_cost_in(
        columns,
        battery,
        charge_price,
        best_uncovered,
        slot_hours,
        break_even_factor,
    )
}

/// [`break_even_unit_cost`] of a view.
fn break_even_unit_cost_in(
    columns: Unchecked<'_, f64, 2>,
    battery: usize,
    charge_price: f64,
    best_uncovered: f64,
    slot_hours: f64,
    break_even_factor: f64,
) -> Result<f64, Error> {
    let column = |index: usize| columns.get((battery, index));
    if column(B_BREAK_EVEN_ACTIVE)? == 0.0 || charge_price <= 0.0 {
        return Ok(0.0);
    }
    let round_trip = column(B_AC_TO_DC)?
        * column(B_CHARGING_EFFICIENCY)?
        * column(B_DISCHARGING_EFFICIENCY)?
        * column(B_REFERENCE_EFFICIENCY)?;
    if round_trip <= 0.0 {
        return Ok(0.0);
    }
    let break_even_price = njit::true_div(charge_price, round_trip)?
        + njit::true_div(column(B_LCOS_PER_WH)?, column(B_REFERENCE_EFFICIENCY)?)?;
    if best_uncovered >= break_even_price {
        return Ok(0.0);
    }
    let dc_wh = column(B_MAX_CHARGE_W)? * slot_hours;
    let ac_wh = njit::true_div(dc_wh, py::max(column(B_AC_TO_DC)?, 1e-9))?;
    Ok(ac_wh * (break_even_price - best_uncovered) * break_even_factor)
}

/// Returns the highest state of charge held for `window` slots \[%\].
///
/// Port of `objective.py:held_full_charge_soc`, compiled code. The values are `earlier`,
/// the first `last` values of `current` and, if `final_pct` is not NaN, `final_pct`, in
/// this order. Without a window this is their maximum; with a window of n slots, the
/// highest minimum over n + 1 consecutive values. A window that does not fit counts the
/// minimum of all values. `-inf` without values.
///
/// # Errors
///
/// The `ValueError` of numba for a negative number of values ("negative dimensions not
/// allowed"), and what [`NdArray::try_filled_compiled`] refuses; see
/// [`eos_numeric::unchecked`] for `last` beyond `current`.
pub fn held_full_charge_soc(
    earlier: &[f64],
    current: &[f64],
    last: i64,
    final_pct: f64,
    window: i64,
) -> Result<f64, Error> {
    held_full_charge_soc_in(
        Unchecked::slice("earlier", earlier),
        Unchecked::slice("current", current),
        last,
        final_pct,
        window,
    )
}

/// [`held_full_charge_soc`] of views.
fn held_full_charge_soc_in(
    earlier: Unchecked<'_, f64, 1>,
    current: Unchecked<'_, f64, 1>,
    last: i64,
    final_pct: f64,
    window: i64,
) -> Result<f64, Error> {
    let head = signed(earlier.shape()[0]);
    let count = head
        .wrapping_add(last)
        .wrapping_add(if final_pct.is_nan() { 0 } else { 1 });
    let Ok(size) = usize::try_from(count) else {
        return Err(Error::value("negative dimensions not allowed"));
    };
    let mut memory = NdArray::try_filled_compiled(&[size], 0.0)?;
    // Written as compiled code writes: for a negative `last` the history ends behind the
    // values, and without values `values[count - 1]` is `values[-1]`.
    let mut writer = UncheckedMut::slice("values", memory.as_mut_slice());
    for position in 0..earlier.shape()[0] {
        writer.set(position, earlier.get(position)?)?;
    }
    for position in 0..last {
        writer.set(head.wrapping_add(position), current.get(position)?)?;
    }
    if count > head.wrapping_add(last) {
        writer.set(count.wrapping_sub(1), final_pct)?;
    }
    let values = memory.as_slice();
    if count == 0 {
        return Ok(f64::NEG_INFINITY);
    }
    if window <= 0 {
        return Ok(njit::max(values).expect("values"));
    }
    if window >= count {
        return Ok(njit::min(values).expect("values"));
    }
    let window = usize::try_from(window).expect("positive");
    let mut best = f64::NEG_INFINITY;
    for begin in 0..size - window {
        let mut lowest = values[begin];
        for &value in &values[begin + 1..=begin + window] {
            if value < lowest {
                lowest = value;
            }
        }
        if lowest > best {
            best = lowest;
        }
    }
    Ok(best)
}

/// The arguments of [`objective_parts`] and [`evaluate_plans`] that the objective prepares
/// once (`Objective._parts_arguments` and the prices of the horizon), in the order of the
/// Python parameters from `battery_columns` to `reserve_miss` without `prices`.
#[derive(Debug, Clone, Copy)]
pub struct PartsInputs<'a> {
    /// Per-battery parameters, see `B_*`.
    pub battery_columns: &'a NdArray<f64>,
    /// Per-vehicle parameters, see `V_*`.
    pub vehicle_columns: &'a NdArray<f64>,
    /// Best uncovered future price per slot.
    pub best_prices: &'a [f64],
    /// Terminal value curve breakpoints; empty for the fixed value.
    pub curve_x: &'a [f64],
    /// Terminal value curve credits.
    pub curve_y: &'a [f64],
    /// Credit 0 for energy `<= 0`.
    pub curve_clamp: bool,
    /// Fixed value of stored energy \[EUR/Wh\].
    pub fixed_price_per_wh: f64,
    /// Multiplier of the break-even penalty.
    pub break_even_factor: f64,
    /// Price of one percent point of missed vehicle target.
    pub vehicle_miss: f64,
    /// Price of one percent point of missed full charge.
    pub full_charge_miss: f64,
    /// Price of import above the limit \[EUR/kWh\].
    pub import_limit_eur_per_kwh: f64,
    /// Value of the stored energy per vehicle, `(vehicles, segments, N_VALUE_COLUMNS)`.
    pub vehicle_values: &'a NdArray<f64>,
    /// Reserve per battery at every slot start and after the last slot
    /// `(batteries, slots + 1)` \[%\]; `(batteries, 0)` without any reserve.
    pub reserve_pct: &'a NdArray<f64>,
    /// Price of one percent point below the reserve for one hour.
    pub reserve_miss: f64,
}

/// [`PartsInputs`] as compiled code reads it.
struct PartsViews<'a> {
    battery_columns: Unchecked<'a, f64, 2>,
    vehicle_columns: Unchecked<'a, f64, 2>,
    best_prices: Unchecked<'a, f64, 1>,
    vehicle_values: Unchecked<'a, f64, 3>,
    reserve_pct: Unchecked<'a, f64, 2>,
    inputs: PartsInputs<'a>,
}

impl<'a> PartsViews<'a> {
    fn of(inputs: &PartsInputs<'a>) -> Result<Self, Error> {
        Ok(Self {
            battery_columns: Unchecked::of("battery_columns", inputs.battery_columns)?,
            vehicle_columns: Unchecked::of("vehicle_columns", inputs.vehicle_columns)?,
            best_prices: Unchecked::slice("best_prices", inputs.best_prices),
            vehicle_values: Unchecked::of("vehicle_values", inputs.vehicle_values)?,
            reserve_pct: Unchecked::of("reserve_pct", inputs.reserve_pct)?,
            inputs: *inputs,
        })
    }
}

/// The start-of-slot state of charge per storage, as compiled code reads `soc_pct`: a
/// part `a[:, middle, :]` of an array of three dimensions (the `device` array of the
/// kernel, or the stacked results of `Objective.evaluate`), whose element `[s, j]` lies at
/// the offset numba computes from the strides of the part.
#[derive(Debug, Clone, Copy)]
struct SocRows<'a> {
    view: Unchecked<'a, f64, 3>,
    middle: usize,
}

impl<'a> SocRows<'a> {
    /// Returns `soc_pct[storage, slot]`.
    fn get(&self, storage: usize, slot: usize) -> Result<f64, Error> {
        Ok(self.view.get((storage, self.middle, slot))?)
    }

    /// Returns `soc_pct[storage]`.
    fn row(&self, storage: usize) -> Unchecked<'a, f64, 1> {
        self.view.sub(storage).sub(self.middle)
    }
}

/// What one simulated run gives [`objective_parts`]: its arguments from `start_slot` to
/// `import_excess_wh`.
#[derive(Debug, Clone, Copy)]
pub struct RunTotals {
    /// First simulated slot of the result.
    pub start_slot: usize,
    /// Number of slots of the horizon.
    pub slots: usize,
    /// Slot duration \[h\].
    pub slot_h: f64,
    /// Part of slot 0 still ahead.
    pub first_slot_fraction: f64,
    /// Cost minus revenue of the simulated slots \[EUR\].
    pub balance: f64,
    /// Import above the connection limit \[Wh\].
    pub import_excess_wh: f64,
}

/// Computes the parts of the objective of one simulated plan into `parts`.
///
/// Port of `objective.py:objective_parts`, compiled code.
///
/// - `soc_pct`: start-of-slot state of charge `(storages, slots - start_slot)` \[%\].
/// - `earlier_soc_pct`: start-of-slot state of charge of the batteries before
///   `start_slot`, `(batteries, k)` \[%\]; a full charge reached there still counts.
/// - `final_soc_wh`: state of charge after the last slot per storage \[Wh\].
/// - `plan_grid_charge`: grid charge levels of the plan `(batteries, slots)`.
/// - `prices`: import prices of the horizon \[EUR/Wh\].
/// - `parts`: result array of [`N_PARTS`] entries.
///
/// # Errors
///
/// `TypingError` for an array of another number of dimensions than the reference's,
/// `OverflowError` for an int above `i64::MAX`, what [`interpolate`],
/// [`held_full_charge_soc`] and [`break_even_unit_cost`] raise, and
/// [`eos_models::Error::Undefined`] for a read or write outside an array (see
/// [`eos_numeric::unchecked`]). `parts` is written only at the end.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn objective_parts(
    run: &RunTotals,
    soc_pct: &NdArray<f64>,
    earlier_soc_pct: &NdArray<f64>,
    final_soc_wh: &[f64],
    plan_grid_charge: &NdArray<f64>,
    batteries: usize,
    prices: &[f64],
    inputs: &PartsInputs<'_>,
    parts: &mut [f64],
) -> Result<(), Error> {
    let soc: Unchecked<'_, f64, 2> = Unchecked::of("soc_pct", soc_pct)?;
    let [storages, length] = soc.shape();
    let soc = SocRows {
        view: Unchecked::at("soc_pct", soc_pct.as_slice(), 0, [storages, 1, length]),
        middle: 0,
    };
    let earlier = Unchecked::of("earlier_soc_pct", earlier_soc_pct)?;
    let plan_grid_charge = Unchecked::of("plan_grid_charge", plan_grid_charge)?;
    let views = PartsViews::of(inputs)?;
    compiled_ints(&[run.start_slot, run.slots, batteries])?;
    objective_parts_in(
        run,
        soc,
        earlier,
        Unchecked::slice("final_soc_wh", final_soc_wh),
        plan_grid_charge,
        batteries,
        Unchecked::slice("prices", prices),
        &views,
        LeadingMut::slice("parts", parts),
    )
}

/// [`objective_parts`] of views.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
fn objective_parts_in(
    run: &RunTotals,
    soc_pct: SocRows<'_>,
    earlier_soc_pct: Unchecked<'_, f64, 2>,
    final_soc_wh: Unchecked<'_, f64, 1>,
    plan_grid_charge: Unchecked<'_, f64, 2>,
    batteries: usize,
    prices: Unchecked<'_, f64, 1>,
    views: &PartsViews<'_>,
    mut parts: LeadingMut<'_, f64, 1>,
) -> Result<(), Error> {
    let inputs = &views.inputs;
    let columns = views.battery_columns;
    let vehicles = views.vehicle_columns;
    let start_slot = signed(run.start_slot);
    let slots = signed(run.slots);
    let length = slots.wrapping_sub(start_slot);

    // Credit for the energy left in the batteries.
    let mut credit = 0.0;
    if batteries > 0 {
        let mut energy = 0.0;
        for battery in 0..batteries {
            // A battery below its minimum has nothing to give, but takes nothing from the
            // others.
            energy += py::max(
                final_soc_wh.get(battery)? - columns.get((battery, B_MIN_SOC_WH))?,
                0.0,
            ) * columns.get((battery, B_DISCHARGING_EFFICIENCY))?
                * columns.get((battery, B_REFERENCE_EFFICIENCY))?;
        }
        credit = if inputs.curve_x.is_empty() {
            energy * inputs.fixed_price_per_wh
        } else {
            interpolate(inputs.curve_x, inputs.curve_y, energy, inputs.curve_clamp)?
        };
    }

    // Vehicle targets and the value of the energy above them, at the same moment.
    let mut vehicle_penalty = 0.0;
    let mut vehicle_value = 0.0;
    let valued = views.vehicle_values.shape()[1] > 0;
    for vehicle in 0..vehicles.shape()[0] {
        if vehicles.get((vehicle, V_ACTIVE))? == 0.0 && !valued {
            continue;
        }
        let storage = batteries + vehicle;
        let capacity = vehicles.get((vehicle, V_CAPACITY_WH))?;
        let final_pct = if capacity > 0.0 {
            final_soc_wh.get(storage)? / capacity * 100.0
        } else {
            0.0
        };
        let deadline = njit::int(vehicles.get((vehicle, V_DEADLINE))?);
        let mut reached = final_pct;
        if deadline >= 0 {
            let index = deadline.wrapping_sub(start_slot);
            if index < length {
                let position = usize::try_from(py::max(index, 0)).expect("not negative");
                reached = soc_pct.get(storage, position)?;
            }
        }
        if valued {
            vehicle_value += stored_energy_value_in(
                views.vehicle_values.sub(vehicle),
                reached / 100.0 * capacity,
            )?;
        }
        let target = vehicles.get((vehicle, V_TARGET))?;
        if vehicles.get((vehicle, V_ACTIVE))? != 0.0 && reached < target {
            vehicle_penalty += (target - reached).abs() * inputs.vehicle_miss;
        }
    }

    // Periodic full charge: the highest state of charge before the deadline counts, held
    // for the hold window if there is one.
    let mut full_penalty = 0.0;
    for battery in 0..batteries {
        let target = columns.get((battery, B_FULL_TARGET))?;
        if target.is_nan() {
            continue;
        }
        let index = njit::int(columns.get((battery, B_FULL_DEADLINE))?).wrapping_sub(start_slot);
        let last = py::min(py::max(index, 0).wrapping_add(1), length);
        let mut final_pct = f64::NAN;
        if index >= length {
            let capacity = columns.get((battery, B_CAPACITY_WH))?;
            final_pct = if capacity > 0.0 {
                final_soc_wh.get(battery)? / capacity * 100.0
            } else {
                0.0
            };
        }
        let reached = held_full_charge_soc_in(
            earlier_soc_pct.sub(battery),
            soc_pct.row(battery),
            last,
            final_pct,
            njit::int(columns.get((battery, B_FULL_WINDOW))?),
        )?;
        if reached < target {
            full_penalty += (target - reached) * inputs.full_charge_miss;
        }
    }

    // Grid charging that cannot earn back its losses.
    let mut break_even = 0.0;
    if inputs.break_even_factor != 0.0 {
        for battery in 0..batteries {
            if columns.get((battery, B_BREAK_EVEN_ACTIVE))? == 0.0 {
                continue;
            }
            for slot in run.start_slot..run.slots {
                let ac_factor = plan_grid_charge.get((battery, slot))?;
                if ac_factor <= 0.0 {
                    continue;
                }
                let scale = if slot == 0 {
                    run.first_slot_fraction
                } else {
                    1.0
                };
                break_even += ac_factor
                    * break_even_unit_cost_in(
                        columns,
                        battery,
                        prices.get(slot)?,
                        views.best_prices.get(slot)?,
                        run.slot_h * scale,
                        inputs.break_even_factor,
                    )?;
            }
        }
    }

    // Reserve for unplanned consumption: every slot start it applies to, from the first
    // simulated one on, and the end of the horizon.
    let mut reserve_penalty = 0.0;
    let reserved = views.reserve_pct.shape()[1] > 0;
    if reserved {
        for battery in 0..batteries {
            let capacity = columns.get((battery, B_CAPACITY_WH))?;
            for boundary in run.start_slot..=run.slots {
                let required = views.reserve_pct.get((battery, boundary))?;
                if required <= 0.0 {
                    continue;
                }
                let soc = if boundary < run.slots {
                    soc_pct.get(battery, boundary - run.start_slot)?
                } else if capacity > 0.0 {
                    final_soc_wh.get(battery)? / capacity * 100.0
                } else {
                    0.0
                };
                if soc < required - 1e-9 {
                    reserve_penalty += (required - soc) * run.slot_h * inputs.reserve_miss;
                }
            }
        }
    }

    let limit_penalty = run.import_excess_wh / 1000.0 * inputs.import_limit_eur_per_kwh;
    // `parts[P_X] = value` writes every element of the part of a wider `parts`, and
    // `parts[P_TOTAL] -= value` changes each of them alike: `total` is what every element of
    // that part holds (nothing is written in between).
    parts.fill(P_BALANCE, run.balance)?;
    parts.fill(P_TERMINAL, credit)?;
    parts.fill(P_VEHICLE, vehicle_penalty)?;
    parts.fill(P_FULL_CHARGE, full_penalty)?;
    parts.fill(P_BREAK_EVEN, break_even)?;
    parts.fill(P_IMPORT_LIMIT, limit_penalty)?;
    let mut total =
        run.balance - credit + vehicle_penalty + full_penalty + break_even + limit_penalty;
    parts.fill(P_TOTAL, total)?;
    parts.fill(P_VEHICLE_VALUE, vehicle_value)?;
    if valued {
        total -= vehicle_value;
        parts.fill(P_TOTAL, total)?;
    }
    parts.fill(P_RESERVE, reserve_penalty)?;
    if reserved {
        total += reserve_penalty;
        parts.fill(P_TOTAL, total)?;
    }
    Ok(())
}

/// Simulates many plans from slot 0 and writes the parts of their objective
/// `(plans, N_PARTS)`.
///
/// Port of `objective.py:evaluate_plans`, compiled code. The arguments of the kernel are
/// those of [`eos_kernel::core::run_batch`], and as there the PV charge permissions can
/// have more than three dimensions; the prices of [`objective_parts`] are `inputs.price`.
/// `parts` can have more than two dimensions: each part is then written to every element
/// of its part of the row, as numba does.
///
/// # Errors
///
/// What [`eos_kernel::core::run_plan`] and [`objective_parts`] return for a plan, and
/// `TypingError` for an array of another number of dimensions than the reference's,
/// before a plan runs.
pub fn evaluate_plans(
    soc_start: &[f64],
    inputs: &KernelInputs<'_>,
    plans: &BatchPlanArrays<'_>,
    parts_inputs: &PartsInputs<'_>,
    parts: &mut NdArray<f64>,
) -> Result<(), Error> {
    // The dimensions of every array, of the nested kernel too, which numba checks before
    // the function runs.
    core::check_inputs(inputs)?;
    core::check_batch(plans)?;
    let views = PartsViews::of(parts_inputs)?;
    let mut parts: LeadingMut<'_, f64, 2> = LeadingMut::of("parts", parts)?;
    let grid_charge: Unchecked<'_, f64, 3> =
        Unchecked::of("plans_grid_charge", plans.plans_grid_charge)?;
    compiled_ints(&[inputs.batteries])?;
    let soc_start = Unchecked::slice("soc_start", soc_start);
    let constants = Unchecked::slice("constants", inputs.constants);
    let count = grid_charge.shape()[0];
    let slots = inputs.pv.len();
    let storages = inputs.s_fields.shape()[0];
    // np.empty: every element is written before it is read.
    let mut series = NdArray::try_filled_compiled(&[N_SERIES, slots], 0.0)?;
    let mut device = NdArray::try_filled_compiled(&[storages, N_DEVICE, slots], 0.0)?;
    let mut totals = vec![0.0; N_TOTALS];
    let mut soc = vec![0.0; storages];
    let no_history = NdArray::try_filled_compiled(&[inputs.batteries, 0], 0.0)?;
    for plan in 0..count {
        for (storage, value) in soc.iter_mut().enumerate() {
            *value = soc_start.get(storage)?;
        }
        core::run_batch_plan(
            &mut soc,
            inputs,
            plans,
            plan,
            &mut series,
            &mut device,
            &mut totals,
        )?;
        let run = RunTotals {
            start_slot: 0,
            slots,
            slot_h: constants.get(C_SLOT_H)?,
            first_slot_fraction: constants.get(C_FIRST_SLOT_FRACTION)?,
            balance: totals[TO_BALANCE],
            import_excess_wh: totals[TO_IMPORT_EXCESS],
        };
        objective_parts_in(
            &run,
            SocRows {
                view: Unchecked::of("device", &device)?,
                middle: DV_SOC_PCT,
            },
            Unchecked::of("no_history", &no_history)?,
            Unchecked::slice("soc", &soc),
            grid_charge.sub(plan),
            inputs.batteries,
            Unchecked::slice("price", inputs.price),
            &views,
            parts.sub_mut(plan),
        )?;
    }
    let _ = series;
    Ok(())
}

/// The bounds of battery sales at each export level: the entries of a Python dict of
/// float keys in its order.
type ExportBounds = Vec<(f64, f64)>;

/// Returns `base + (estimate if estimate is not None else 0.0)` of numpy arrays: an
/// estimate of one value is added to every slot, base values of one value broadcast to the
/// estimate, and `+ 0.0` turns `-0.0` into `0.0`.
fn plus_estimate(base: &[f64], estimate: Option<&[f64]>) -> Result<Vec<f64>, Error> {
    let Some(estimate) = estimate else {
        return Ok(base.iter().map(|&value| value + 0.0).collect());
    };
    if base.len() == estimate.len() {
        Ok(base.iter().zip(estimate).map(|(a, b)| a + b).collect())
    } else if estimate.len() == 1 {
        Ok(base.iter().map(|&value| value + estimate[0]).collect())
    } else if base.len() == 1 {
        Ok(estimate.iter().map(|&value| base[0] + value).collect())
    } else {
        Err(Error::value(format!(
            "operands could not be broadcast together with shapes ({},) ({},) ",
            base.len(),
            estimate.len()
        )))
    }
}

/// Returns the numpy shape of a message of an assignment: `(2,5)`.
fn compact_shape(shape: &[usize]) -> String {
    match shape {
        [length] => format!("({length},)"),
        _ => format!(
            "({})",
            shape
                .iter()
                .map(ToString::to_string)
                .collect::<Vec<_>>()
                .join(",")
        ),
    }
}

/// `stacked[rows, 0] = source` of numpy for a target part of `(rows, length)`: leading axes
/// of length 1 of a source of more than two dimensions are dropped, a missing axis or one
/// of length 1 broadcasts.
fn assign_rows(
    target: &mut [f64],
    rows: usize,
    length: usize,
    source: &NdArray<f64>,
) -> Result<(), Error> {
    let mut shape = source.shape();
    while let [1, rest @ ..] = shape
        && rest.len() >= 2
    {
        shape = rest;
    }
    let fits = |given: usize, wanted: usize| given == wanted || given == 1;
    let (source_rows, source_length) = match *shape {
        [] => (1, 1),
        [c] if fits(c, length) => (1, c),
        [r, c] if fits(r, rows) && fits(c, length) => (r, c),
        _ => {
            return Err(Error::value(format!(
                "could not broadcast input array from shape {} into shape {}",
                compact_shape(shape),
                compact_shape(&[rows, length])
            )));
        }
    };
    let values = source.as_slice();
    for row in 0..rows {
        for slot in 0..length {
            let r = if source_rows == 1 { 0 } else { row };
            let c = if source_length == 1 { 0 } else { slot };
            target[row * length + slot] = values[r * source_length + c];
        }
    }
    Ok(())
}

/// Returns `int()` of a float column of the objective that holds an int of 64 bits (a
/// deadline, a hold): the float rounds it, and from 2^63 - 1 on Python reads back 2^63,
/// which `i128` holds. Python's errors for NaN and the infinities, which such a column does
/// not hold.
fn column_int(value: f64) -> Result<i128, Error> {
    if value.is_nan() {
        return Err(Error::value("cannot convert float NaN to integer"));
    }
    if value.is_infinite() {
        return Err(Error::Model(eos_models::Error::Overflow(
            "cannot convert float infinity to integer".to_owned(),
        )));
    }
    #[allow(
        clippy::cast_possible_truncation,
        reason = "a float of an int of 64 bits, exact in i128"
    )]
    Ok(value as i128)
}

/// The objective of a planning problem, prepared once and evaluated cheaply per plan.
///
/// Port of `objective.py:Objective`. The private attributes of the reference that the
/// constructor prepares can be read with the methods of their names (`battery_columns`
/// for `_battery_columns`, ...).
#[derive(Debug, Clone)]
pub struct Objective<'a> {
    problem: &'a PlanningProblem,
    settings: ObjectiveSettings,
    battery_columns: NdArray<f64>,
    has_full_charge: bool,
    reserve_pct: NdArray<f64>,
    vehicle_columns: NdArray<f64>,
    vehicle_segments: Vec<NdArray<f64>>,
    vehicle_values: NdArray<f64>,
    curve: ValueCurve,
    heat_value: Vec<f64>,
    break_even_best: Vec<f64>,
}

impl<'a> Objective<'a> {
    /// Prepares the terminal value curve and the lookup tables of the penalties.
    ///
    /// Port of `objective.py:Objective.__init__`. `None` for the settings takes
    /// [`ObjectiveSettings::default`] (fixed value 0 and no targets).
    ///
    /// # Errors
    ///
    /// - `ValueError` for targets that are not one per device ("vehicle_targets needs one
    ///   entry per vehicle.", and so for `full_charge_targets` and `reserve_targets` per
    ///   battery).
    /// - What [`combine_batteries`], the curve ([`build_continuation_curve`],
    ///   [`build_tail_value_curve`], [`eos_kernel::core::rated_export_energy_ac_wh`]),
    ///   [`heat_value_per_wh`] and [`best_uncovered_prices`] return.
    /// - [`eos_models::Error::Undefined`] for several NaN export levels of the lookahead:
    ///   Python keys a dict by them, and whether two NaN keys are one depends on whether
    ///   they are the same float object.
    pub fn new(
        problem: &'a PlanningProblem,
        settings: Option<ObjectiveSettings>,
    ) -> Result<Self, Error> {
        let settings = settings.unwrap_or_default();
        let batteries = problem.batteries.len();
        let vehicles = problem.vehicles.len();
        if !settings.vehicle_targets.is_empty() && settings.vehicle_targets.len() != vehicles {
            return Err(Error::value("vehicle_targets needs one entry per vehicle."));
        }
        if !settings.full_charge_targets.is_empty()
            && settings.full_charge_targets.len() != batteries
        {
            return Err(Error::value(
                "full_charge_targets needs one entry per battery.",
            ));
        }
        if !settings.reserve_targets.is_empty() && settings.reserve_targets.len() != batteries {
            return Err(Error::value("reserve_targets needs one entry per battery."));
        }
        let slot_h = problem.slot_duration_h;
        let slots = problem.slots();
        // A dict by battery number: the last inverter of a number counts.
        let inverter_of = |index: usize| {
            problem
                .inverters
                .iter()
                .rev()
                .find(|inverter| inverter.battery_index == Some(index))
                .ok_or_else(|| Error::Key(index.to_string()))
        };

        let mut columns = NdArray::try_filled(&[batteries, N_BATTERY_COLUMNS], 0.0)?;
        let mut free_ac_wh = 0.0;
        for (index, battery) in problem.batteries.iter().enumerate() {
            let unit = inverter_of(index)?;
            let reference = reference_dc_to_ac_efficiency(unit, slot_h)?;
            let min_soc_wh = battery.min_soc_pct / 100.0 * battery.capacity_wh;
            let target = settings
                .full_charge_targets
                .get(index)
                .and_then(Option::as_ref);
            let ac_possible = unit.ac_to_dc_efficiency > 0.0
                && unit.max_ac_charge_power_w.is_none_or(|limit| limit > 0.0);
            #[allow(
                clippy::cast_precision_loss,
                reason = "a Python int into a float64 array"
            )]
            let row = [
                min_soc_wh,
                battery.discharging_efficiency,
                reference,
                unit.ac_to_dc_efficiency,
                battery.charging_efficiency,
                battery.max_charge_power_w,
                battery.lcos_per_kwh / 1000.0,
                if ac_possible { 1.0 } else { 0.0 },
                target.map_or(f64::NAN, |target| target.target_soc_pct),
                target.map_or(0.0, |target| target.deadline_slot as f64),
                battery.capacity_wh,
                target.map_or(0.0, |target| target.hold_slots as f64),
            ];
            columns.as_mut_slice()[index * N_BATTERY_COLUMNS..(index + 1) * N_BATTERY_COLUMNS]
                .copy_from_slice(&row);
            let initial_wh = battery.initial_soc_pct / 100.0 * battery.capacity_wh;
            free_ac_wh +=
                py::max(0.0, initial_wh - min_soc_wh) * battery.discharging_efficiency * reference;
        }
        let has_full_charge = (0..batteries).any(|b| !columns[[b, B_FULL_TARGET]].is_nan());
        let mut reserve_pct = NdArray::try_filled(&[batteries, 0], 0.0)?;
        if settings.reserve_targets.iter().any(Option::is_some) {
            reserve_pct = NdArray::try_filled(&[batteries, slots + 1], 0.0)?;
            for (index, reserve) in settings.reserve_targets.iter().enumerate() {
                let Some(reserve) = reserve else {
                    continue;
                };
                let width = slots + 1;
                let required =
                    &reserve.required_percent[..py::min(reserve.required_percent.len(), width)];
                reserve_pct.as_mut_slice()[index * width..index * width + required.len()]
                    .copy_from_slice(required);
            }
        }

        let mut vehicle_columns = NdArray::try_filled(&[vehicles, N_VEHICLE_COLUMNS], 0.0)?;
        let mut segments = Vec::with_capacity(vehicles);
        for (index, vehicle) in problem.vehicles.iter().enumerate() {
            let wanted = settings.vehicle_targets.get(index).and_then(Option::as_ref);
            vehicle_columns[[index, V_CAPACITY_WH]] = vehicle.capacity_wh;
            vehicle_columns[[index, V_DEADLINE]] = -1.0;
            let rows = value_segments(wanted, vehicle);
            let has_rows = rows.shape()[0] > 0;
            segments.push(rows);
            let Some(wanted) = wanted else {
                continue;
            };
            if wanted.target_soc_pct > vehicle.initial_soc_pct {
                vehicle_columns[[index, V_ACTIVE]] = 1.0;
                vehicle_columns[[index, V_TARGET]] = wanted.target_soc_pct;
            }
            if let Some(deadline) = wanted.deadline_slot
                && (vehicle_columns[[index, V_ACTIVE]] != 0.0 || has_rows)
            {
                #[allow(
                    clippy::cast_precision_loss,
                    reason = "a Python int into a float64 array"
                )]
                let deadline = deadline as f64;
                vehicle_columns[[index, V_DEADLINE]] = deadline;
            }
        }
        let width = segments
            .iter()
            .map(|rows| rows.shape()[0])
            .max()
            .unwrap_or(0);
        let mut vehicle_values = NdArray::try_filled(&[vehicles, width, N_VALUE_COLUMNS], 0.0)?;
        for (index, rows) in segments.iter().enumerate() {
            let start = index * width * N_VALUE_COLUMNS;
            vehicle_values.as_mut_slice()[start..start + rows.len()]
                .copy_from_slice(rows.as_slice());
        }

        let mut objective = Self {
            problem,
            settings,
            battery_columns: columns,
            has_full_charge,
            reserve_pct,
            vehicle_columns,
            vehicle_segments: segments,
            vehicle_values,
            curve: ValueCurve::default(),
            heat_value: Vec::new(),
            break_even_best: vec![0.0; slots],
        };

        // Terminal value: one combined battery; mode and curve are decided once.
        let mut tail_in_use = false;
        if batteries > 0 {
            let (combined, combined_inverter) =
                combine_batteries(&problem.batteries, &problem.inverters)?;
            let reference_total = reference_dc_to_ac_efficiency(&combined_inverter, slot_h)?;
            if objective.settings.terminal_value.mode == "AUTO" {
                objective.curve =
                    objective.build_curve(&combined, &combined_inverter, reference_total)?;
                tail_in_use = !objective.curve.clamp_at_zero && !objective.curve.empty();
            }
        }
        objective.heat_value = problem
            .thermal
            .iter()
            .map(|unit| heat_value_per_wh(unit, problem, objective.settings.thermal.terminal_scale))
            .collect::<Result<_, _>>()?;
        if batteries > 0 && !tail_in_use {
            // The load forecast does not hold the planned heat pumps; a grid charge can
            // supply them.
            let mut load_wh = problem.load_wh.clone();
            for device in &problem.thermal {
                let electric_w = match device.expected_slot_heat_w() {
                    Some(heat_w) => expected_slot_electric_w(device, heat_w)?,
                    None => expected_slot_electric_w(
                        device,
                        &vec![device.expected_heat_w(); device.slots()],
                    )?,
                };
                // A device covers the slots of the problem.
                for ((load, power), hours) in
                    load_wh.iter_mut().zip(electric_w).zip(device.slot_hours())
                {
                    *load += power * hours;
                }
            }
            objective.break_even_best =
                best_uncovered_prices(&problem.import_price_per_wh, &load_wh, free_ac_wh)?;
        } else {
            for battery in 0..batteries {
                objective.battery_columns[[battery, B_BREAK_EVEN_ACTIVE]] = 0.0;
            }
        }
        Ok(objective)
    }

    /// Bounds sales at each shared level using the power of each physical inverter pair.
    ///
    /// Port of `objective.py:Objective._export_capacity_by_rate_wh`: a dict by level, so
    /// equal levels are one entry (the first level, the value of the last); every NaN level
    /// is an entry.
    fn export_capacity_by_rate_wh(&self, rates: &[f64]) -> Result<ExportBounds, Error> {
        let problem = self.problem;
        if !problem.direct_marketing || rates.is_empty() {
            return Ok(Vec::new());
        }
        let slot_h = problem.slot_duration_h;
        let arrays = problem.kernel_arrays()?;
        let mut bounds: ExportBounds = Vec::new();
        for &rate in rates {
            let mut energies = Vec::new();
            for (index, inverter) in problem.inverters.iter().enumerate() {
                let Some(battery) = inverter.battery_index else {
                    continue;
                };
                energies.push(py::min(
                    inverter.max_power_w * slot_h,
                    core::rated_export_energy_ac_wh(
                        &arrays.storage_fields,
                        &arrays.storage_tables,
                        &arrays.inverter_fields,
                        &arrays.curve_x,
                        &arrays.curve_y,
                        index,
                        battery,
                        rate,
                        slot_h,
                        1.0,
                    )?,
                ));
            }
            // An empty sum is the int 0 in the reference; a problem with batteries always
            // has an inverter of a battery.
            let value = py::sum(&energies);
            // A NaN is a key of its own: two NaN levels are one key of the dict if they are
            // the same float object, two otherwise. Both give the same curve: their
            // capacities are equal, so a second entry does not change the maximum, and
            // `tail_actions` drops NaN levels, so no action looks one up.
            match bounds.iter_mut().find(|(key, _)| *key == rate) {
                Some(entry) => entry.1 = value,
                None => bounds.push((rate, value)),
            }
        }
        Ok(bounds)
    }

    /// Builds the concave curve, refined by the tail lookahead where the settings ask for
    /// it.
    ///
    /// Port of `objective.py:Objective._build_curve`.
    fn build_curve(
        &self,
        battery: &StorageParams,
        inverter: &InverterParams,
        reference: f64,
    ) -> Result<ValueCurve, Error> {
        let problem = self.problem;
        let terminal = &self.settings.terminal_value;
        let tail_slots = problem.tail_pv_wh.len();
        let concat = |a: &[f64], b: &[f64]| [a, b].concat();
        let pv_full = concat(&problem.pv_wh, &problem.tail_pv_wh);
        // The value of stored energy follows the forecast: a reserve planned as a margin on
        // the load is no consumption to expect after the horizon.
        let forecast_load: Vec<f64> = if problem.load_margin_wh.is_empty() {
            problem.load_wh.clone()
        } else {
            problem
                .load_wh
                .iter()
                .zip(&problem.load_margin_wh)
                .map(|(load, margin)| load - margin)
                .collect()
        };
        let load_full = concat(&forecast_load, &problem.tail_load_wh);
        let price_full = concat(
            &problem.import_price_per_wh,
            &problem.tail_import_price_per_wh,
        );
        let tariff_full = concat(
            &problem.feed_in_tariff_per_wh,
            &problem.tail_feed_in_tariff_per_wh,
        );
        let end_slot = signed(problem.slots() + tail_slots);
        let highest_wh = highest_soc_wh(battery, &problem.batteries);
        let max_energy_wh = py::max(
            highest_wh - battery.min_soc_pct / 100.0 * battery.capacity_wh,
            0.0,
        ) * battery.discharging_efficiency
            * reference;
        let window = terminal.window_slots;
        let base_window = trailing_window(Some(&load_full), end_slot, window);
        // The load forecast does not hold the planned heat pumps. They go on after the
        // horizon, so energy left in the battery supplies them, too.
        let expected: Vec<f64> = problem
            .thermal
            .iter()
            .map(expected_electric_w)
            .collect::<Result<_, _>>()?;
        let thermal_wh = problem.slot_duration_h * py::sum(&expected);
        let with_thermal =
            |values: &[f64]| -> Vec<f64> { values.iter().map(|&v| v + thermal_wh).collect() };
        let window_load = plus_estimate(
            &with_thermal(&base_window),
            terminal.appliance_estimate_window_wh.as_deref(),
        )?;
        let export_bounds = self.export_capacity_by_rate_wh(&terminal.tail_export_rates)?;
        let mut export_capacity_wh = export_bounds
            .iter()
            .map(|&(_, capacity)| capacity)
            .reduce(py::max)
            .unwrap_or(0.0);
        if let Some(limit) = problem.grid.export_limit_w {
            export_capacity_wh = py::min(export_capacity_wh, limit * problem.slot_duration_h);
        }
        let prices = trailing_window(Some(&price_full), end_slot, window);
        let pv = trailing_window(Some(&pv_full), end_slot, window);
        let tariffs = trailing_window(Some(&tariff_full), end_slot, window);
        let continuation = build_continuation_curve(&ContinuationArgs {
            lcos_per_kwh: battery.lcos_per_kwh,
            dc_to_ac_efficiency: reference,
            grid_export_allowed: export_capacity_wh > 0.0,
            max_export_wh_per_slot: Some(export_capacity_wh),
            ..ContinuationArgs::new(&prices, &window_load, &pv, &tariffs, max_energy_wh)
        });
        if !terminal.lookahead {
            return Ok(continuation);
        }
        let tail_load = plus_estimate(
            &with_thermal(&problem.tail_load_wh),
            terminal.appliance_estimate_tail_wh.as_deref(),
        )?;
        let export_rates: Vec<f64> = export_bounds
            .iter()
            .filter(|&&(_, capacity)| capacity > 0.0)
            .map(|&(rate, _)| rate)
            .collect();
        let pv_inverters: Vec<InverterParams> = problem
            .inverters
            .iter()
            .filter(|unit| unit.battery_index.is_none())
            .cloned()
            .collect();
        build_tail_value_curve(&TailCurveArgs {
            battery,
            inverter,
            slot_duration_h: problem.slot_duration_h,
            prices_per_wh: &problem.tail_import_price_per_wh,
            load_wh: &tail_load,
            pv_wh: &problem.tail_pv_wh,
            feed_in_per_wh: &problem.tail_feed_in_tariff_per_wh,
            continuation: &continuation,
            charge_rates: &terminal.tail_charge_rates,
            export_rates: &export_rates,
            direct_marketing: problem.direct_marketing,
            grid_points: 101,
            grid_export_limit_w: problem.grid.export_limit_w,
            export_capacity_by_rate_wh: Some(&export_bounds),
            pv_charge_switchable: terminal.tail_pv_charge_switchable,
            discharge_limit: terminal.tail_discharge_limit,
            grid_import_limit_w: problem.grid.import_limit_w,
            import_excess_eur_per_wh: self.settings.import_limit_eur_per_kwh / 1000.0,
            highest_wh: Some(highest_wh),
            pv_inverters: &pv_inverters,
        })
    }

    /// The problem.
    #[must_use]
    pub fn problem(&self) -> &PlanningProblem {
        self.problem
    }

    /// The settings (the defaults where the constructor got none).
    #[must_use]
    pub fn settings(&self) -> &ObjectiveSettings {
        &self.settings
    }

    /// The terminal value curve; empty for the fixed value. `Objective.curve`.
    #[must_use]
    pub fn curve(&self) -> &ValueCurve {
        &self.curve
    }

    /// The per-battery parameters, see `B_*`. `Objective._battery_columns`.
    #[must_use]
    pub fn battery_columns(&self) -> &NdArray<f64> {
        &self.battery_columns
    }

    /// Whether a battery has a full charge target. `Objective._has_full_charge`.
    #[must_use]
    pub fn has_full_charge(&self) -> bool {
        self.has_full_charge
    }

    /// The reserve per battery and slot boundary \[%\]. `Objective._reserve_pct`.
    #[must_use]
    pub fn reserve_pct(&self) -> &NdArray<f64> {
        &self.reserve_pct
    }

    /// The per-vehicle parameters, see `V_*`. `Objective._vehicle_columns`.
    #[must_use]
    pub fn vehicle_columns(&self) -> &NdArray<f64> {
        &self.vehicle_columns
    }

    /// The value segments per vehicle. `Objective._vehicle_segments`.
    #[must_use]
    pub fn vehicle_segments(&self) -> &[NdArray<f64>] {
        &self.vehicle_segments
    }

    /// The value segments of all vehicles in one array. `Objective._vehicle_values`.
    #[must_use]
    pub fn vehicle_values(&self) -> &NdArray<f64> {
        &self.vehicle_values
    }

    /// The end value of a Wh of heat per thermal device. `Objective._heat_value`.
    #[must_use]
    pub fn heat_values(&self) -> &[f64] {
        &self.heat_value
    }

    /// The best uncovered future price per slot. `Objective._break_even_best`.
    #[must_use]
    pub fn break_even_best(&self) -> &[f64] {
        &self.break_even_best
    }

    /// Returns usable battery energy at the control horizon end, in AC Wh.
    ///
    /// Port of `objective.py:Objective.terminal_energy_wh`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for fewer final states than batteries.
    pub fn terminal_energy_wh(&self, final_soc_wh: &[f64]) -> Result<f64, Error> {
        let batteries = self.battery_columns.shape()[0];
        let mut energy = 0.0;
        for battery in 0..batteries {
            let soc = final_soc_wh[numpy_index(battery, final_soc_wh.len())?];
            energy += py::max(soc - self.battery_columns[[battery, B_MIN_SOC_WH]], 0.0)
                * self.battery_columns[[battery, B_DISCHARGING_EFFICIENCY]]
                * self.battery_columns[[battery, B_REFERENCE_EFFICIENCY]];
        }
        Ok(energy)
    }

    /// Returns the credit of the usable battery energy at the end of the horizon.
    ///
    /// Port of `objective.py:Objective.terminal_credit`.
    ///
    /// # Errors
    ///
    /// What [`Self::terminal_energy_wh`] and [`interpolate`] return.
    pub fn terminal_credit(&self, final_soc_wh: &[f64]) -> Result<f64, Error> {
        let energy = self.terminal_energy_wh(final_soc_wh)?;
        if self.curve.energy_wh.is_empty() {
            Ok(energy * self.settings.terminal_value.fixed_price_per_wh)
        } else {
            interpolate(
                &self.curve.energy_wh,
                &self.curve.value_eur,
                energy,
                self.curve.clamp_at_zero,
            )
        }
    }

    /// Returns the credit of the battery energy for many final states, as
    /// [`Self::terminal_credit`], with numpy: final states of shape `(..., storages)` give
    /// one credit per leading index. A last axis of one value broadcasts to the batteries,
    /// and one battery to a last axis of any length (of none the credit of no energy).
    ///
    /// Port of `objective.py:Objective.terminal_credit_many`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for an array of no dimension and its `ValueError` for a last
    /// axis that does not broadcast to the batteries; `Undefined` for credits beyond the
    /// memory bound of the port, of an empty array too.
    pub fn terminal_credit_many(&self, final_soc_wh: &NdArray<f64>) -> Result<NdArray<f64>, Error> {
        let batteries = self.battery_columns.shape()[0];
        let shape = final_soc_wh.shape();
        let Some((&width, leading)) = shape.split_last() else {
            if batteries == 0 {
                return Ok(NdArray::try_filled(&[], 0.0)?);
            }
            return Err(Error::index(
                "too many indices for array: array is 0-dimensional, but 1 were indexed",
            ));
        };
        if batteries == 0 {
            return Ok(NdArray::try_filled(leading, 0.0)?);
        }
        // `final_soc_wh[..., :batteries] - columns[:, k]`: numpy broadcasts an axis of length
        // 1 on either side, so one battery takes a last axis of any length, 0 included.
        let taken = py::min(width, batteries);
        if taken != batteries && taken != 1 && batteries != 1 {
            let mut sliced = leading.to_vec();
            sliced.push(taken);
            return Err(Error::value(format!(
                "operands could not be broadcast together with shapes {} ({batteries},) ",
                compact_shape(&sliced)
            )));
        }
        // The credit array, before anything else is reserved: numpy's `MemoryError` for a
        // leading shape no address space holds, also of an empty array.
        let mut output = NdArray::try_filled(leading, 0.0)?;
        let rows = output.len();
        let length = if taken == 1 { batteries } else { taken };
        let values = final_soc_wh.as_slice();
        let mut energy = Vec::with_capacity(rows);
        let mut terms = vec![0.0; length];
        for row in 0..rows {
            for (position, term) in terms.iter_mut().enumerate() {
                let soc = values[row * width + if taken == 1 { 0 } else { position }];
                let battery = if batteries == 1 { 0 } else { position };
                *term = np::maximum(soc - self.battery_columns[[battery, B_MIN_SOC_WH]], 0.0)
                    * self.battery_columns[[battery, B_DISCHARGING_EFFICIENCY]]
                    * self.battery_columns[[battery, B_REFERENCE_EFFICIENCY]];
            }
            energy.push(np::sum(&terms));
        }
        let credit = if self.curve.energy_wh.is_empty() {
            energy
                .iter()
                .map(|&e| e * self.settings.terminal_value.fixed_price_per_wh)
                .collect()
        } else {
            let mut credit =
                np::interp_array(&energy, &self.curve.energy_wh, &self.curve.value_eur)
                    .map_err(|error| Error::value(error.to_string()))?;
            if self.curve.clamp_at_zero {
                for (value, &e) in credit.iter_mut().zip(&energy) {
                    if e <= 0.0 {
                        *value = 0.0;
                    }
                }
            }
            credit
        };
        output.as_mut_slice().copy_from_slice(&credit);
        Ok(output)
    }

    /// Returns the end value of one Wh of heat stored in a thermal device \[EUR/Wh\].
    ///
    /// Port of `objective.py:Objective.heat_value_per_wh`.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a device the problem does not have.
    pub fn heat_value_per_wh(&self, device: usize) -> Result<f64, Error> {
        tuple_item(&self.heat_value, device).copied()
    }

    /// Returns the end value penalty of the final temperatures of a thermal device
    /// \[EUR\].
    ///
    /// Port of `objective.py:Objective.thermal_terminal_eur`.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a device the problem does not have,
    /// and what [`heat_shortfall_eur`] returns.
    pub fn thermal_terminal_eur(
        &self,
        device: usize,
        final_temperature_c: &[f64],
    ) -> Result<f64, Error> {
        let unit = tuple_item(&self.problem.thermal, device)?;
        heat_shortfall_eur(
            final_temperature_c,
            unit.reference_temperature_c(),
            unit.capacity_wh_per_k(),
            self.heat_value[device],
        )
    }

    /// Returns the comfort and the protection price \[EUR/Kh\].
    ///
    /// Port of `objective.py:Objective.thermal_prices`.
    #[must_use]
    pub fn thermal_prices(&self) -> (f64, f64) {
        let thermal = &self.settings.thermal;
        (thermal.comfort_eur_per_kh, thermal.protection_eur_per_kh)
    }

    /// Returns the comfort, protection and end value parts of a thermal result \[EUR\].
    ///
    /// Port of `objective.py:Objective.thermal_penalties`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for a result of fewer devices than the problem, and what
    /// [`Self::thermal_terminal_eur`] returns.
    pub fn thermal_penalties(&self, thermal: &ThermalResult) -> Result<(f64, f64, f64), Error> {
        let (comfort_price, protection_price) = self.thermal_prices();
        let mut comfort = 0.0;
        let mut protection = 0.0;
        let mut terminal = 0.0;
        for device in 0..self.problem.thermal.len() {
            let under = thermal.under_kh();
            let over = thermal.over_kh();
            let kept = thermal.protection_kh();
            comfort += comfort_price
                * (under[numpy_index(device, under.len())?]
                    + over[numpy_index(device, over.len())?]);
            protection += protection_price * kept[numpy_index(device, kept.len())?];
            let temperatures = thermal
                .temperature_c()
                .get(device)
                .ok_or_else(|| Error::index("list index out of range"))?;
            let [steps, states] = [temperatures.shape()[0], temperatures.shape()[1]];
            if steps == 0 {
                return Err(Error::index(
                    "index -1 is out of bounds for axis 0 with size 0",
                ));
            }
            let last = &temperatures.as_slice()[(steps - 1) * states..steps * states];
            terminal += self.thermal_terminal_eur(device, last)?;
        }
        Ok((comfort, protection, terminal))
    }

    /// Returns per slot the break-even penalty of grid charging at level 1.0 \[EUR\].
    ///
    /// Port of `objective.py:Objective.break_even_cost_per_level`. The penalty of a plan is
    /// the sum over its grid charge slots of level times this value.
    ///
    /// # Errors
    ///
    /// What [`break_even_unit_cost`] returns.
    pub fn break_even_cost_per_level(&self, battery: usize) -> Result<Vec<f64>, Error> {
        let problem = self.problem;
        (0..problem.slots())
            .map(|slot| {
                let scale = if slot == 0 {
                    problem.first_slot_fraction
                } else {
                    1.0
                };
                break_even_unit_cost(
                    &self.battery_columns,
                    battery,
                    problem.import_price_per_wh[slot],
                    self.break_even_best[slot],
                    problem.slot_duration_h * scale,
                    self.settings.ac_break_even_factor,
                )
            })
            .collect()
    }

    /// Returns `(target_pct, deadline_slot)` of the periodic full charge of a battery.
    ///
    /// Port of `objective.py:Objective.full_charge_target`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for a battery the problem does not have.
    pub fn full_charge_target(&self, battery: usize) -> Result<Option<(f64, i128)>, Error> {
        let battery = numpy_index(battery, self.battery_columns.shape()[0])?;
        let target = self.battery_columns[[battery, B_FULL_TARGET]];
        if target.is_nan() {
            return Ok(None);
        }
        let deadline = column_int(self.battery_columns[[battery, B_FULL_DEADLINE]])?;
        Ok(Some((target, deadline)))
    }

    /// Whether a battery has a reserve for unplanned consumption in this problem.
    ///
    /// Port of `objective.py:Objective.has_reserve`.
    #[must_use]
    pub fn has_reserve(&self) -> bool {
        self.reserve_pct.shape()[1] > 0
    }

    /// Returns the reserve of a battery at every slot start and after the last slot
    /// \[Wh\]; 0 where none applies, empty if no battery of the problem has a reserve.
    ///
    /// Port of `objective.py:Objective.reserve_wh`.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a battery the problem does not have,
    /// where a battery has a reserve.
    pub fn reserve_wh(&self, battery: usize) -> Result<Vec<f64>, Error> {
        if !self.has_reserve() {
            return Ok(Vec::new());
        }
        let capacity = tuple_item(&self.problem.batteries, battery)?.capacity_wh;
        let width = self.reserve_pct.shape()[1];
        Ok(
            self.reserve_pct.as_slice()[battery * width..(battery + 1) * width]
                .iter()
                .map(|&pct| pct / 100.0 * capacity)
                .collect(),
        )
    }

    /// Returns the penalty of a Wh below the reserve of a battery at one slot start
    /// \[EUR\].
    ///
    /// Port of `objective.py:Objective.reserve_miss_per_wh`.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a battery the problem does not have.
    pub fn reserve_miss_per_wh(&self, battery: usize) -> Result<f64, Error> {
        let capacity = tuple_item(&self.problem.batteries, battery)?.capacity_wh;
        if capacity <= 0.0 {
            return Ok(0.0);
        }
        Ok(
            self.settings.reserve_miss_eur_per_pct_h * self.problem.slot_duration_h * 100.0
                / capacity,
        )
    }

    /// Returns the consecutive slots a battery has to hold its full charge (0: once).
    ///
    /// Port of `objective.py:Objective.full_charge_window`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for a battery the problem does not have.
    pub fn full_charge_window(&self, battery: usize) -> Result<i128, Error> {
        let battery = numpy_index(battery, self.battery_columns.shape()[0])?;
        column_int(self.battery_columns[[battery, B_FULL_WINDOW]])
    }

    /// Returns `(target_pct, deadline_slot)` of an active vehicle target; the deadline is
    /// `None` for the end of the horizon.
    ///
    /// Port of `objective.py:Objective.vehicle_target`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for a vehicle the problem does not have.
    pub fn vehicle_target(&self, vehicle: usize) -> Result<Option<(f64, Option<i128>)>, Error> {
        let vehicle = numpy_index(vehicle, self.vehicle_columns.shape()[0])?;
        if self.vehicle_columns[[vehicle, V_ACTIVE]] == 0.0 {
            return Ok(None);
        }
        let deadline = column_int(self.vehicle_columns[[vehicle, V_DEADLINE]])?;
        Ok(Some((
            self.vehicle_columns[[vehicle, V_TARGET]],
            (deadline >= 0).then_some(deadline),
        )))
    }

    /// Returns the value of the energy stored in a vehicle, see [`stored_energy_value`];
    /// no rows without (active) value steps.
    ///
    /// Port of `objective.py:Objective.vehicle_value`.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for a vehicle the problem does not have.
    pub fn vehicle_value(&self, vehicle: usize) -> Result<&NdArray<f64>, Error> {
        tuple_item(&self.vehicle_segments, vehicle)
    }

    /// Returns the slot at whose start a vehicle is judged, `None` for the end of the
    /// horizon.
    ///
    /// Port of `objective.py:Objective.vehicle_deadline`.
    ///
    /// # Errors
    ///
    /// numpy's `IndexError` for a vehicle the problem does not have.
    pub fn vehicle_deadline(&self, vehicle: usize) -> Result<Option<i128>, Error> {
        let vehicle = numpy_index(vehicle, self.vehicle_columns.shape()[0])?;
        let deadline = column_int(self.vehicle_columns[[vehicle, V_DEADLINE]])?;
        Ok((deadline >= 0).then_some(deadline))
    }

    /// Returns the arguments of [`objective_parts`] the objective prepared.
    ///
    /// Port of `objective.py:Objective._parts_arguments`.
    #[must_use]
    pub fn parts_inputs(&self) -> PartsInputs<'_> {
        let settings = &self.settings;
        PartsInputs {
            battery_columns: &self.battery_columns,
            vehicle_columns: &self.vehicle_columns,
            best_prices: &self.break_even_best,
            curve_x: &self.curve.energy_wh,
            curve_y: &self.curve.value_eur,
            curve_clamp: self.curve.clamp_at_zero,
            fixed_price_per_wh: settings.terminal_value.fixed_price_per_wh,
            break_even_factor: settings.ac_break_even_factor,
            vehicle_miss: settings.vehicle_miss_eur_per_pct,
            full_charge_miss: settings.full_charge_miss_eur_per_pct,
            import_limit_eur_per_kwh: settings.import_limit_eur_per_kwh,
            vehicle_values: &self.vehicle_values,
            reserve_pct: &self.reserve_pct,
            reserve_miss: settings.reserve_miss_eur_per_pct_h,
        }
    }

    /// Returns the parts of the objective of a simulated plan.
    ///
    /// Port of `objective.py:Objective.evaluate`. `result` may come from a partial run;
    /// the parts then cover the slots from its `start_slot` on. `earlier_soc_pct` is the
    /// start-of-slot state of charge of the batteries before the partial run
    /// `(batteries, start_slot)` \[%\]: a full charge reached there still counts. It is
    /// used only where a battery has a full charge target and it has elements.
    ///
    /// # Errors
    ///
    /// numpy's `ValueError` for states of charge of the result that do not fit the
    /// storages of the problem, and what [`objective_parts`] and
    /// [`Self::thermal_penalties`] return.
    pub fn evaluate(
        &self,
        plan: &Plan,
        result: &SimulationResult,
        earlier_soc_pct: Option<&NdArray<f64>>,
    ) -> Result<ObjectiveBreakdown, Error> {
        let problem = self.problem;
        let mut parts = [0.0; N_PARTS];
        let batteries = problem.batteries.len();
        let vehicles = problem.vehicles.len();
        // `result.soc_pct.shape[1]`.
        let Some(&length) = result.soc_pct.shape().get(1) else {
            return Err(Error::index("tuple index out of range"));
        };
        // The stacked states (storages, 1, length) that the reference views as
        // `stacked[:, 0, :]`.
        let mut stacked = NdArray::try_filled(&[batteries + vehicles, 1, length], 0.0)?;
        let (head, tail) = stacked.as_mut_slice().split_at_mut(batteries * length);
        assign_rows(head, batteries, length, &result.soc_pct)?;
        assign_rows(tail, vehicles, length, &result.vehicle_soc_pct)?;
        let no_history = NdArray::try_filled(&[batteries, 0], 0.0)?;
        let earlier = match earlier_soc_pct {
            Some(earlier) if self.has_full_charge && !earlier.is_empty() => earlier,
            _ => &no_history,
        };
        let run = RunTotals {
            start_slot: result.start_slot,
            slots: problem.slots(),
            slot_h: problem.slot_duration_h,
            first_slot_fraction: problem.first_slot_fraction,
            balance: result.total_balance_eur,
            import_excess_wh: result.total_import_excess_wh,
        };
        let views = PartsViews::of(&self.parts_inputs())?;
        compiled_ints(&[run.start_slot, run.slots, batteries])?;
        objective_parts_in(
            &run,
            SocRows {
                view: Unchecked::of("soc_pct", &stacked)?,
                middle: 0,
            },
            Unchecked::of("earlier_soc_pct", earlier)?,
            Unchecked::slice("final_soc_wh", &result.final_soc_wh),
            Unchecked::of("plan_grid_charge", &plan.battery_grid_charge)?,
            batteries,
            Unchecked::slice("prices", &problem.import_price_per_wh),
            &views,
            LeadingMut::slice("parts", &mut parts),
        )?;
        let mut total = parts[P_TOTAL];
        let (mut comfort, mut protection, mut terminal) = (0.0, 0.0, 0.0);
        if let Some(thermal) = &result.thermal {
            (comfort, protection, terminal) = self.thermal_penalties(thermal)?;
            total += comfort + protection + terminal;
        }
        Ok(ObjectiveBreakdown {
            balance_eur: parts[P_BALANCE],
            terminal_value_eur: parts[P_TERMINAL],
            vehicle_target_penalty_eur: parts[P_VEHICLE],
            full_charge_penalty_eur: parts[P_FULL_CHARGE],
            ac_break_even_penalty_eur: parts[P_BREAK_EVEN],
            import_limit_penalty_eur: parts[P_IMPORT_LIMIT],
            total_eur: total,
            comfort_penalty_eur: comfort,
            protection_penalty_eur: protection,
            heat_terminal_eur: terminal,
            vehicle_value_eur: parts[P_VEHICLE_VALUE],
            reserve_penalty_eur: parts[P_RESERVE],
        })
    }

    /// Simulates many plans from slot 0 in one compiled call and returns their objective.
    ///
    /// Port of `objective.py:Objective.evaluate_batch`. Plans whose heat plans differ are
    /// evaluated one by one ([`Self::evaluate_each`]). The thermal parts are those of the
    /// first plan, for all plans; the total adds their `sum()`, which Python computes with
    /// compensation, where [`Self::evaluate`] adds them from the left.
    ///
    /// # Errors
    ///
    /// What [`plan_arrays`] returns for a plan, what [`shared_thermal_load`],
    /// [`evaluate_plans`] and [`Self::thermal_penalties`] return, and numpy's `ValueError`
    /// for appliance starts of more bytes than `i64::MAX`.
    pub fn evaluate_batch(&self, plans: &[Plan]) -> Result<ObjectiveBatch, Error> {
        let problem = self.problem;
        let count = plans.len();
        let batteries = problem.batteries.len();
        let vehicles = problem.vehicles.len();
        let slots = problem.slots();
        let arrays: Vec<_> = plans
            .iter()
            .map(|plan| plan_arrays(problem, plan))
            .collect::<Result<_, _>>()?;
        let cycles = arrays
            .iter()
            .map(|plan| plan.plan_starts.columns())
            .max()
            .unwrap_or(1);
        // np.stack of one array of every plan: (plans, rows, slots).
        let stack = |views: Vec<View2<'_, f64>>, rows: usize| -> Result<NdArray<f64>, Error> {
            let mut stacked = NdArray::try_filled(&[count, rows, slots], 0.0)?;
            let size = rows * slots;
            for (position, view) in views.iter().enumerate() {
                for row in 0..rows {
                    let offset = position * size + row * slots;
                    stacked.as_mut_slice()[offset..offset + slots].copy_from_slice(view.row(row));
                }
            }
            Ok(stacked)
        };
        let appliances = problem.appliances.len();
        let mut starts = NdArray::try_filled(&[count, appliances, cycles.max(1)], -1_i64)?;
        for (position, plan) in arrays.iter().enumerate() {
            for appliance in 0..appliances {
                for (cycle, &start) in plan.plan_starts.row(appliance).iter().enumerate() {
                    starts[[position, appliance, cycle]] = start;
                }
            }
        }
        let mut parts = NdArray::try_filled(&[count, N_PARTS], 0.0)?;
        let Some(load) = shared_thermal_load(problem, plans)? else {
            return self.evaluate_each(plans);
        };
        let inputs = kernel_arguments(problem, Some(&load))?;
        let grid_charge = stack(
            arrays.iter().map(|p| p.plan_grid_charge).collect(),
            batteries,
        )?;
        let discharge_limit = stack(
            arrays.iter().map(|p| p.plan_discharge_limit).collect(),
            batteries,
        )?;
        let pv_charge = stack(arrays.iter().map(|p| p.plan_pv_charge).collect(), batteries)?;
        let export = stack(arrays.iter().map(|p| p.plan_export).collect(), batteries)?;
        let vehicle_charge = stack(
            arrays.iter().map(|p| p.plan_vehicle_charge).collect(),
            vehicles,
        )?;
        let batch = BatchPlanArrays {
            plans_grid_charge: &grid_charge,
            plans_discharge_limit: &discharge_limit,
            plans_pv_charge: &pv_charge,
            plans_export: &export,
            plans_vehicle_charge: &vehicle_charge,
            plans_starts: &starts,
        };
        evaluate_plans(
            &initial_state(problem)?,
            &inputs,
            &batch,
            &self.parts_inputs(),
            &mut parts,
        )?;
        let column =
            |part: usize| -> Vec<f64> { (0..count).map(|plan| parts[[plan, part]]).collect() };
        let mut total = column(P_TOTAL);
        let mut comfort = vec![0.0; count];
        let mut protection = vec![0.0; count];
        let mut terminal = vec![0.0; count];
        if !problem.thermal.is_empty() && count > 0 {
            // The plans share their heat plans, so their thermal parts are equal.
            let (shared_comfort, shared_protection, shared_terminal) =
                self.thermal_penalties(&simulate_thermal(problem, &plans[0], 0, None)?)?;
            comfort.fill(shared_comfort);
            protection.fill(shared_protection);
            terminal.fill(shared_terminal);
            let shared = py::sum(&[shared_comfort, shared_protection, shared_terminal]);
            for value in &mut total {
                *value += shared;
            }
        }
        Ok(ObjectiveBatch {
            balance_eur: column(P_BALANCE),
            terminal_value_eur: column(P_TERMINAL),
            vehicle_target_penalty_eur: column(P_VEHICLE),
            full_charge_penalty_eur: column(P_FULL_CHARGE),
            ac_break_even_penalty_eur: column(P_BREAK_EVEN),
            import_limit_penalty_eur: column(P_IMPORT_LIMIT),
            total_eur: total,
            comfort_penalty_eur: comfort,
            protection_penalty_eur: protection,
            heat_terminal_eur: terminal,
            vehicle_value_eur: column(P_VEHICLE_VALUE),
            reserve_penalty_eur: column(P_RESERVE),
        })
    }

    /// Evaluates plans one by one (plans whose heat plans differ need their own load).
    ///
    /// Port of `objective.py:Objective._evaluate_each`.
    ///
    /// # Errors
    ///
    /// What [`simulate::simulate`] and [`Self::evaluate`] return for a plan.
    pub fn evaluate_each(&self, plans: &[Plan]) -> Result<ObjectiveBatch, Error> {
        let parts: Vec<ObjectiveBreakdown> = plans
            .iter()
            .map(|plan| {
                let result = simulate::simulate(self.problem, plan, 0, None, None, None)?;
                self.evaluate(plan, &result, None)
            })
            .collect::<Result<_, Error>>()?;
        let column = |part: fn(&ObjectiveBreakdown) -> f64| parts.iter().map(part).collect();
        Ok(ObjectiveBatch {
            balance_eur: column(|p| p.balance_eur),
            terminal_value_eur: column(|p| p.terminal_value_eur),
            vehicle_target_penalty_eur: column(|p| p.vehicle_target_penalty_eur),
            full_charge_penalty_eur: column(|p| p.full_charge_penalty_eur),
            ac_break_even_penalty_eur: column(|p| p.ac_break_even_penalty_eur),
            import_limit_penalty_eur: column(|p| p.import_limit_penalty_eur),
            total_eur: column(|p| p.total_eur),
            comfort_penalty_eur: column(|p| p.comfort_penalty_eur),
            protection_penalty_eur: column(|p| p.protection_penalty_eur),
            heat_terminal_eur: column(|p| p.heat_terminal_eur),
            vehicle_value_eur: column(|p| p.vehicle_value_eur),
            reserve_penalty_eur: column(|p| p.reserve_penalty_eur),
        })
    }
}
