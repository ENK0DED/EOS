//! Terminal value with a lookahead: the finite tail solved backwards once.
//!
//! Port of `akkudoktoreos/optimization/tailvalue.py`.
//!
//! Beyond the planning horizon the forecasts continue for some hours (the tail). A Bellman
//! recursion over a grid of stored-energy states finds, per state at the end of the
//! horizon, the best cash flow the battery can earn in the tail plus the continuation value
//! after it. The lookahead uses the same slot kernel as the executable plan
//! ([`eos_kernel::core::run_plan`], one slot at a time), with the inverters without a
//! battery beside that of the battery.
//!
//! The curve is neither monotone nor clamped: an empty battery can earn money by charging
//! at negative prices and selling later.

use eos_kernel::core::{
    self, DV_CHARGE_STORED, DV_DISCHARGE_RAW, KernelInputs, N_DEVICE, N_SERIES, N_TOTALS,
    PlanArrays, SR_FEED_IN, SR_IMPORT, TO_COST, TO_IMPORT_EXCESS, TO_REVENUE,
};
use eos_kernel::selfconsumption::load_table;
use eos_models::inverter::{
    self as inv, InverterParams, pack_inverters, reference_dc_to_ac_efficiency,
};
use eos_models::storage::{StorageParams, pack_storages};
use eos_numeric::unchecked::{Leading, LeadingMut, Unchecked, UncheckedMut};
use eos_numeric::{NdArray, View2, np, py};

use crate::Error;
use crate::error::numpy_index;
use crate::solutionmodel::{TailDiagnostics, TailPlanSlot};
use crate::terminalvalue::{ValueCurve, highest_soc_wh, interpolate, interpolate_with};

/// A tail action: (PV charging allowed, discharge ceiling, grid charge level, export
/// level). `tailvalue.py:TailAction`.
pub type TailAction = (i64, f64, f64, f64);

/// Returns the actions the lookahead chooses from in every slot.
///
/// Port of `tailvalue.py:tail_actions`.
///
/// Local discharge takes the highest ceiling the battery may have (`discharge_limit`, the
/// Python default is 1.0; not above 0, also NaN: no such action). Local discharge and grid
/// charging allow PV charging. A switchable battery may idle with
/// PV charging disabled. Direct battery sales always disable PV charging. A level counts
/// if it is above 0 (not NaN).
#[must_use]
pub fn tail_actions(
    charge_rates: &[f64],
    export_rates: &[f64],
    direct_marketing: bool,
    pv_charge_switchable: bool,
    discharge_limit: f64,
) -> Vec<TailAction> {
    let mut actions: Vec<TailAction> = vec![(1, 0.0, 0.0, 0.0)];
    if discharge_limit > 0.0 {
        actions.push((1, discharge_limit, 0.0, 0.0));
    }
    actions.extend(
        charge_rates
            .iter()
            .filter(|&&rate| rate > 0.0)
            .map(|&rate| (1, 0.0, rate, 0.0)),
    );
    if pv_charge_switchable {
        actions.push((0, 0.0, 0.0, 0.0));
    }
    if direct_marketing {
        actions.extend(
            export_rates
                .iter()
                .filter(|&&rate| rate > 0.0)
                .map(|&rate| (0, 1.0, 0.0, rate)),
        );
    }
    actions
}

/// The arrays of the one-slot problem the lookahead simulates (`tailvalue.py:_scratch`),
/// those `_step` writes and those it hands on unchanged.
struct Scratch {
    grid_charge: NdArray<f64>,
    discharge_limit: NdArray<f64>,
    pv_charge: NdArray<f64>,
    export: NdArray<f64>,
    vehicle_charge: NdArray<f64>,
    starts: NdArray<i64>,
    s_available: NdArray<f64>,
    run_energy: NdArray<f64>,
    run_slots: NdArray<i64>,
    pinned: NdArray<f64>,
    series: NdArray<f64>,
    device: NdArray<f64>,
    totals: Vec<f64>,
    s_floor: NdArray<f64>,
}

impl Scratch {
    fn new() -> Self {
        let filled = |shape: &[usize], value: f64| {
            NdArray::try_filled_compiled(shape, value).expect("a small array")
        };
        Self {
            grid_charge: filled(&[1, 1], 0.0),
            discharge_limit: filled(&[1, 1], 0.0),
            pv_charge: filled(&[1, 1], 0.0),
            export: filled(&[1, 1], 0.0),
            vehicle_charge: filled(&[0, 1], 0.0),
            starts: NdArray::try_filled_compiled(&[0, 1], 0_i64).expect("a small array"),
            s_available: filled(&[1, 1], 1.0),
            run_energy: filled(&[0, 1], 0.0),
            run_slots: NdArray::try_filled_compiled(&[0], 0_i64).expect("a small array"),
            pinned: filled(&[0, 1], 0.0),
            series: filled(&[N_SERIES, 1], 0.0),
            device: filled(&[1, N_DEVICE, 1], 0.0),
            totals: vec![0.0; N_TOTALS],
            // The discharge floor: none after the control horizon.
            s_floor: filled(&[1, 1], 0.0),
        }
    }

    /// Checks the number of dimensions of the arrays `_step` hands to the kernel, as numba
    /// does when it compiles `solve_tail` or `replay_tail`: before the function runs, also
    /// for a tail without slots.
    fn check(&self, tail: &TailInputs<'_>) -> Result<(), Error> {
        let one = [0.0];
        core::check_inputs(&self.inputs(tail, &one, &one, &one, &one))?;
        Ok(())
    }

    /// Returns the arguments of the kernel for one slot of the tail.
    fn inputs<'a>(
        &'a self,
        tail: &TailInputs<'a>,
        pv: &'a [f64],
        load: &'a [f64],
        price: &'a [f64],
        tariff: &'a [f64],
    ) -> KernelInputs<'a> {
        KernelInputs {
            constants: tail.constants,
            pv,
            load,
            price,
            tariff,
            load_axis: tail.load_axis,
            load_levels: tail.load_levels,
            load_values: tail.load_values,
            s_fields: tail.s_fields,
            s_tables: tail.s_tables,
            s_rates: tail.s_rates,
            s_available: &self.s_available,
            s_floor: &self.s_floor,
            batteries: 1,
            i_fields: tail.i_fields,
            curve_x: tail.curve_x,
            curve_y: tail.curve_y,
            run_energy: &self.run_energy,
            run_slots: &self.run_slots,
            pinned: &self.pinned,
        }
    }
}

/// The arrays of the tail and of the battery that [`solve_tail`] and [`replay_tail`]
/// take: their arguments from `prices` to `curve_y`, without `states`, the value tables
/// and the outputs.
#[derive(Debug, Clone, Copy)]
pub struct TailInputs<'a> {
    /// Import prices of the tail \[EUR/Wh\].
    pub prices: &'a [f64],
    /// Load of the tail \[Wh\].
    pub loads: &'a [f64],
    /// PV generation of the tail \[Wh\].
    pub pvs: &'a [f64],
    /// Feed-in tariff of the tail \[EUR/Wh\].
    pub tariffs: &'a [f64],
    /// The action table, one row per action: the columns of [`TailAction`] and, if
    /// there are five, the rated export limit of the action \[Wh\].
    pub actions: &'a NdArray<f64>,
    /// Kernel constants of the one-slot problem.
    pub constants: &'a [f64],
    /// Mean load axis of the direct consumption table.
    pub load_axis: &'a [f64],
    /// Minute load levels of the table.
    pub load_levels: &'a [f64],
    /// Probabilities of the table.
    pub load_values: &'a NdArray<f64>,
    /// Storage scalars of the battery.
    pub s_fields: &'a NdArray<f64>,
    /// Storage curves of the battery.
    pub s_tables: &'a NdArray<f64>,
    /// Charge levels of the battery.
    pub s_rates: &'a NdArray<f64>,
    /// Inverter scalars.
    pub i_fields: &'a NdArray<f64>,
    /// Inverter curve fractions.
    pub curve_x: &'a NdArray<f64>,
    /// Inverter curve efficiencies.
    pub curve_y: &'a NdArray<f64>,
}

/// Applies one tail action in one slot from one stored-energy state; returns the next
/// state. The slot results stay in `buffers` (series, device columns, totals).
///
/// Port of `tailvalue.py:_step`, compiled code in the reference.
fn step(
    buffers: &mut Scratch,
    state: f64,
    slot: usize,
    tail: &TailInputs<'_>,
    action: Unchecked<'_, f64, 1>,
) -> Result<f64, Error> {
    let i_fields: Unchecked<'_, f64, 2> = Unchecked::of("i_fields", tail.i_fields)?;
    let max_ac = i_fields.get((0_usize, inv::F_MAX_AC_CHARGE_W))?;
    let ac_enabled = i_fields.get((0_usize, inv::F_AC_TO_DC_EFFICIENCY))? > 0.0
        && (max_ac.is_nan() || max_ac > 0.0);
    let ac_rate = action.get(2_usize)?;
    let export_rate = action.get(3_usize)?;
    let mut soc = [state];
    let pv = [Unchecked::slice("pvs", tail.pvs).get(slot)?];
    let load = [Unchecked::slice("loads", tail.loads).get(slot)?];
    let price = [Unchecked::slice("prices", tail.prices).get(slot)?];
    let tariff = [Unchecked::slice("tariffs", tail.tariffs).get(slot)?];
    buffers.grid_charge.as_mut_slice()[0] = ac_rate;
    // PV charging is allowed where the battery may charge at all.
    buffers.pv_charge.as_mut_slice()[0] = if ac_rate > 0.0 && ac_enabled {
        1.0
    } else {
        action.get(0_usize)?
    };
    buffers.discharge_limit.as_mut_slice()[0] = action.get(1_usize)?;
    buffers.export.as_mut_slice()[0] = export_rate;
    let rated_export_limit_wh = if action.shape()[0] > 4 {
        action.get(4_usize)?
    } else {
        f64::INFINITY
    };
    let inputs = KernelInputs {
        constants: tail.constants,
        pv: &pv,
        load: &load,
        price: &price,
        tariff: &tariff,
        load_axis: tail.load_axis,
        load_levels: tail.load_levels,
        load_values: tail.load_values,
        s_fields: tail.s_fields,
        s_tables: tail.s_tables,
        s_rates: tail.s_rates,
        s_available: &buffers.s_available,
        s_floor: &buffers.s_floor,
        batteries: 1,
        i_fields: tail.i_fields,
        curve_x: tail.curve_x,
        curve_y: tail.curve_y,
        run_energy: &buffers.run_energy,
        run_slots: &buffers.run_slots,
        pinned: &buffers.pinned,
    };
    let plan = PlanArrays {
        plan_grid_charge: View2::of(&buffers.grid_charge),
        plan_discharge_limit: View2::of(&buffers.discharge_limit),
        plan_pv_charge: View2::of(&buffers.pv_charge),
        plan_export: View2::of(&buffers.export),
        plan_vehicle_charge: View2::of(&buffers.vehicle_charge),
        plan_starts: View2::of(&buffers.starts),
    };
    core::run_plan(
        0,
        &mut soc,
        &inputs,
        &plan,
        &mut buffers.series,
        &mut buffers.device,
        &mut buffers.totals,
        None,
        rated_export_limit_wh,
    )?;
    Ok(soc[0])
}

/// Returns the reward of the last step: revenue minus cost of the slot, minus the price of
/// its import above the limit.
fn reward(buffers: &Scratch, import_excess_eur_per_wh: f64) -> f64 {
    buffers.totals[TO_REVENUE]
        - buffers.totals[TO_COST]
        - buffers.totals[TO_IMPORT_EXCESS] * import_excess_eur_per_wh
}

/// Solves the tail backwards; writes values, operating and continuation part per state.
///
/// Port of `tailvalue.py:solve_tail`, compiled code in the reference.
///
/// `continuation_values` are the continuation credit per state at the end of the tail;
/// the results hold the situation at the start of the tail (the end of the horizon).
/// `value_table` (slots + 1 rows) keeps the value per state at the start of every slot,
/// the last row being the continuation; [`replay_tail`] walks the tail forwards with it.
/// `import_excess_eur_per_wh` prices import above the limit, as in the control horizon. An
/// export action is skipped in a slot whose tariff is `<= 0` (not NaN); a slot where every
/// action is skipped gives the value `-inf` and sets the operating and the continuation
/// part of every state to 0.
///
/// # Errors
///
/// What [`eos_kernel::core::run_plan`] and [`interpolate`] return, the `ValueError` of
/// numba for a last row of `value_table` that `continuation_values` does not fit ("cannot
/// assign slice of shape (4,) from input of shape (3,)"; one value fills the row),
/// `TypingError` for an array of another number of dimensions than the reference's (of the
/// kernel too, before anything is written, also for a tail without slots), and
/// [`eos_models::Error::Undefined`] for a read or write outside an array.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn solve_tail(
    tail: &TailInputs<'_>,
    states: &[f64],
    continuation_values: &[f64],
    values_out: &mut [f64],
    operating_out: &mut [f64],
    continuation_out: &mut [f64],
    value_table: &mut NdArray<f64>,
    import_excess_eur_per_wh: f64,
) -> Result<(), Error> {
    let actions: Unchecked<'_, f64, 2> = Unchecked::of("actions", tail.actions)?;
    // Two or more dimensions: `value_table[slot, i] = value` writes every element of a part.
    Leading::<'_, f64, 2>::of("value_table", value_table)?;
    let tariffs = Unchecked::slice("tariffs", tail.tariffs);
    let states_view = Unchecked::slice("states", states);
    let mut values_out = UncheckedMut::slice("values_out", values_out);
    let mut operating_out = UncheckedMut::slice("operating_out", operating_out);
    let mut continuation_out = UncheckedMut::slice("continuation_out", continuation_out);
    let slots = tail.prices.len();
    let count = states.len();
    let mut operating = vec![0.0; count];
    // `continuation_values.copy()`: written at the positions of the states, unchecked.
    let mut continuation_memory = continuation_values.to_vec();
    let mut continuation = UncheckedMut::slice("continuation", &mut continuation_memory);
    let mut best = vec![0.0; count];
    let mut best_operating = vec![0.0; count];
    let mut best_continuation = vec![0.0; count];
    let mut buffers = Scratch::new();
    buffers.check(tail)?;
    let mut next_states = vec![0.0; count];
    let mut rewards = vec![0.0; count];
    assign_row(value_table, slots, continuation_values)?;
    let mut value_table: LeadingMut<'_, f64, 2> = LeadingMut::of("value_table", value_table)?;
    for slot in (0..slots).rev() {
        for i in 0..count {
            best[i] = f64::NEG_INFINITY;
            best_operating[i] = 0.0;
            best_continuation[i] = 0.0;
        }
        for action in 0..actions.shape()[0] {
            if actions.get((action, 3_usize))? > 0.0 && tariffs.get(slot)? <= 0.0 {
                continue;
            }
            for i in 0..count {
                next_states[i] = step(
                    &mut buffers,
                    states_view.get(i)?,
                    slot,
                    tail,
                    actions.sub(action),
                )?;
                rewards[i] = reward(&buffers, import_excess_eur_per_wh);
            }
            for i in 0..count {
                let candidate_operating =
                    rewards[i] + interpolate(states, &operating, next_states[i], false)?;
                let candidate_continuation =
                    interpolate_with(states, continuation.read(), next_states[i], false)?;
                let candidate = candidate_operating + candidate_continuation;
                if candidate > best[i] {
                    best[i] = candidate;
                    best_operating[i] = candidate_operating;
                    best_continuation[i] = candidate_continuation;
                }
            }
        }
        operating.copy_from_slice(&best_operating);
        for (i, &value) in best_continuation.iter().enumerate() {
            continuation.set(i, value)?;
        }
        for (i, &value) in best.iter().enumerate() {
            values_out.set(i, value)?;
            value_table.fill((slot, i), value)?;
        }
    }
    for (i, &value) in operating.iter().enumerate().take(count) {
        operating_out.set(i, value)?;
        continuation_out.set(i, continuation.get(i)?)?;
    }
    Ok(())
}

/// `table[row, :] = values` of compiled code for a `values` of one dimension: numpy
/// broadcasting of `values` to the part `table[row]`, whose last dimension must have the
/// length of `values`, or `values` one value (measured on numba 0.68.1 for parts of one
/// and two dimensions).
fn assign_row(table: &mut NdArray<f64>, row: usize, values: &[f64]) -> Result<(), Error> {
    let shape = table.shape().to_vec();
    let part = &shape[1..];
    let last = part.last().copied().unwrap_or(1);
    if values.len() != last && values.len() != 1 {
        return Err(Error::value(format!(
            "cannot assign slice of shape {} from input of shape ({},)",
            eos_numeric::pyfmt::shape_repr(part),
            values.len()
        )));
    }
    // The elements of a part: none if a dimension is 0. A product beyond `usize` belongs
    // to a table without rows (every array of elements has a size), whose part is outside.
    let size = if part.contains(&0) {
        Some(0)
    } else {
        part.iter()
            .try_fold(1_usize, |size, &length| size.checked_mul(length))
    };
    // `table[row]` lies outside the memory for a row behind the table; compiled code does
    // not check it.
    let range = size
        .and_then(|size| {
            let start = row.checked_mul(size)?;
            Some(start..start.checked_add(size)?)
        })
        .filter(|range| range.end <= table.len() || range.is_empty());
    let Some(range) = range else {
        return Err(eos_numeric::unchecked::Error::Outside {
            array: "value_table",
            index: format!("[{row}]"),
            shape: eos_numeric::pyfmt::shape_repr(&shape),
            write: true,
        }
        .into());
    };
    for (position, element) in table.as_mut_slice()[range].iter_mut().enumerate() {
        *element = values[if values.len() == 1 {
            0
        } else {
            position % last
        }];
    }
    Ok(())
}

/// Column of the trace [`replay_tail`] writes per slot: the chosen action.
pub const RP_ACTION: usize = 0;
/// Column of the trace: stored energy at the start of the slot \[Wh\].
pub const RP_SOC_START_WH: usize = 1;
/// Column of the trace: stored energy at the end of the slot \[Wh\].
pub const RP_SOC_END_WH: usize = 2;
/// Column of the trace: revenue minus cost of the slot \[EUR\].
pub const RP_REWARD: usize = 3;
/// Column of the trace: value of the state after the slot \[EUR\].
pub const RP_REMAINING: usize = 4;
/// Column of the trace: grid import \[Wh\].
pub const RP_IMPORT: usize = 5;
/// Column of the trace: grid feed-in \[Wh\].
pub const RP_EXPORT: usize = 6;
/// Column of the trace: stored charge energy \[Wh\].
pub const RP_CHARGE: usize = 7;
/// Column of the trace: energy taken from the battery \[Wh\].
pub const RP_DISCHARGE: usize = 8;
/// Number of columns of the trace.
pub const RP_COLUMNS: usize = 9;

/// Walks the tail forwards from one state, choosing the action the recursion chose.
///
/// Port of `tailvalue.py:replay_tail`, compiled code in the reference.
///
/// Per slot every action is simulated by `_step` and valued as its reward plus the value
/// of the next state in `value_table`; the first best action wins, as in the backward
/// recursion. `trace` gets one row per slot (`RP_*` columns), `candidates` the value of
/// every action per slot (`-inf` for a skipped export action). A slot whose actions are
/// all skipped keeps its row of `trace`, and the next slot starts from its
/// `RP_SOC_END_WH`.
///
/// # Errors
///
/// What [`eos_kernel::core::run_plan`] and [`interpolate`] return, `TypingError` for an
/// array of another number of dimensions than the reference's (of the kernel too, also for
/// a tail without slots), and [`eos_models::Error::Undefined`] for a read or write outside
/// an array.
pub fn replay_tail(
    tail: &TailInputs<'_>,
    states: &[f64],
    value_table: &NdArray<f64>,
    start_state_wh: f64,
    trace: &mut NdArray<f64>,
    candidates: &mut NdArray<f64>,
    import_excess_eur_per_wh: f64,
) -> Result<(), Error> {
    let actions: Unchecked<'_, f64, 2> = Unchecked::of("actions", tail.actions)?;
    let value_table: Unchecked<'_, f64, 2> = Unchecked::of("value_table", value_table)?;
    let mut trace: UncheckedMut<'_, f64, 2> = UncheckedMut::of("trace", trace)?;
    // Two or more dimensions: `candidates[slot, action] = value` writes every element of a
    // part.
    let mut candidates: LeadingMut<'_, f64, 2> = LeadingMut::of("candidates", candidates)?;
    let tariffs = Unchecked::slice("tariffs", tail.tariffs);
    let mut buffers = Scratch::new();
    buffers.check(tail)?;
    let mut state = start_state_wh;
    for slot in 0..tail.prices.len() {
        let mut best = f64::NEG_INFINITY;
        for action in 0..actions.shape()[0] {
            if actions.get((action, 3_usize))? > 0.0 && tariffs.get(slot)? <= 0.0 {
                candidates.fill((slot, action), f64::NEG_INFINITY)?;
                continue;
            }
            let next_state = step(&mut buffers, state, slot, tail, actions.sub(action))?;
            let reward = reward(&buffers, import_excess_eur_per_wh);
            let remaining = interpolate_with(states, value_table.sub(slot + 1), next_state, false)?;
            let candidate = reward + remaining;
            candidates.fill((slot, action), candidate)?;
            if candidate > best {
                best = candidate;
                #[allow(clippy::cast_precision_loss, reason = "an action number, exact")]
                trace.set((slot, RP_ACTION), action as f64)?;
                trace.set((slot, RP_SOC_START_WH), state)?;
                trace.set((slot, RP_SOC_END_WH), next_state)?;
                trace.set((slot, RP_REWARD), reward)?;
                trace.set((slot, RP_REMAINING), remaining)?;
                trace.set((slot, RP_IMPORT), buffers.series[[SR_IMPORT, 0]])?;
                trace.set((slot, RP_EXPORT), buffers.series[[SR_FEED_IN, 0]])?;
                trace.set((slot, RP_CHARGE), buffers.device[[0, DV_CHARGE_STORED, 0]])?;
                trace.set(
                    (slot, RP_DISCHARGE),
                    buffers.device[[0, DV_DISCHARGE_RAW, 0]],
                )?;
            }
        }
        state = trace.get((slot, RP_SOC_END_WH))?;
    }
    Ok(())
}

/// What the backward recursion leaves behind so the tail path can be walked forwards.
///
/// Port of the frozen dataclass `tailvalue.py:TailTrace`. Of the kernel arguments it keeps
/// the arrays of the battery and its inverter; the load table is that of
/// [`load_table`], which the reference keeps too.
#[derive(Debug, Clone, PartialEq)]
pub struct TailTrace {
    /// Prices \[EUR/Wh\], load \[Wh\], PV \[Wh\] and feed-in tariff \[EUR/Wh\] of the tail.
    pub arrays: [Vec<f64>; 4],
    /// Stored-energy grid \[Wh\].
    pub states: Vec<f64>,
    /// Value per state at the start of every slot (last row: continuation).
    pub value_table: NdArray<f64>,
    /// The action table the recursion chose from.
    pub actions: NdArray<f64>,
    /// Kernel constants of the one-slot problem.
    pub constants: Vec<f64>,
    /// Storage scalars of the battery.
    pub s_fields: NdArray<f64>,
    /// Storage curves of the battery.
    pub s_tables: NdArray<f64>,
    /// Charge levels of the battery.
    pub s_rates: NdArray<f64>,
    /// Inverter scalars.
    pub i_fields: NdArray<f64>,
    /// Inverter curve fractions.
    pub curve_x: NdArray<f64>,
    /// Inverter curve efficiencies.
    pub curve_y: NdArray<f64>,
    /// Capacity of the battery \[Wh\].
    pub capacity_wh: f64,
    /// Lower stored-energy limit \[Wh\].
    pub min_soc_wh: f64,
    /// Usable AC energy per Wh stored above the limit.
    pub conversion: f64,
    /// Slot duration \[h\].
    pub slot_duration_h: f64,
    /// Price of import above the limit \[EUR/Wh\] (Python default 0.0).
    pub import_excess_eur_per_wh: f64,
}

impl TailTrace {
    /// Returns the arrays [`solve_tail`] and [`replay_tail`] take.
    #[must_use]
    pub fn inputs(&self) -> TailInputs<'_> {
        let table = load_table();
        TailInputs {
            prices: &self.arrays[0],
            loads: &self.arrays[1],
            pvs: &self.arrays[2],
            tariffs: &self.arrays[3],
            actions: &self.actions,
            constants: &self.constants,
            load_axis: &table.axis,
            load_levels: &table.levels,
            load_values: &table.values,
            s_fields: &self.s_fields,
            s_tables: &self.s_tables,
            s_rates: &self.s_rates,
            i_fields: &self.i_fields,
            curve_x: &self.curve_x,
            curve_y: &self.curve_y,
        }
    }
}

/// The arguments of [`build_tail_value_curve`] (keyword arguments in the reference).
#[derive(Debug, Clone)]
pub struct TailCurveArgs<'a> {
    /// The (combined) house battery.
    pub battery: &'a StorageParams,
    /// Its inverter.
    pub inverter: &'a InverterParams,
    /// Slot duration \[h\].
    pub slot_duration_h: f64,
    /// Import prices of the tail \[EUR/Wh\].
    pub prices_per_wh: &'a [f64],
    /// Base load of the tail, including the expected load of the appliances and of the
    /// planned heat pumps \[Wh\].
    pub load_wh: &'a [f64],
    /// PV generation of the tail \[Wh\].
    pub pv_wh: &'a [f64],
    /// Feed-in tariff of the tail \[EUR/Wh\].
    pub feed_in_per_wh: &'a [f64],
    /// The curve valid after the tail (concave proxy).
    pub continuation: &'a ValueCurve,
    /// Grid charge levels the lookahead may choose.
    pub charge_rates: &'a [f64],
    /// Battery export levels (direct marketing only).
    pub export_rates: &'a [f64],
    /// Whether direct marketing is enabled, including PV behaviour.
    pub direct_marketing: bool,
    /// Number of states of the stored-energy grid (Python default 101), the `num` of
    /// `np.linspace`.
    pub grid_points: i64,
    /// Grid feed-in power limit \[W\]; `None` means unlimited (the Python default).
    pub grid_export_limit_w: Option<f64>,
    /// Combined AC energy available for battery sale at each export level \[Wh/slot\]: the
    /// entries of the Python dict in its order, the keys distinct. `None` is the Python
    /// default; an empty dict is `Some` without entries, and gives every action the limit
    /// 0.
    pub export_capacity_by_rate_wh: Option<&'a [(f64, f64)]>,
    /// Whether all pooled batteries permit switching off PV charging (Python default
    /// `True`).
    pub pv_charge_switchable: bool,
    /// Highest ceiling of the local discharge, as factor of the rated power (Python default
    /// 1.0).
    pub discharge_limit: f64,
    /// Grid import power limit \[W\]; `None` means unlimited (the Python default). A battery
    /// that shaves peaks keeps to it as in the control horizon.
    pub grid_import_limit_w: Option<f64>,
    /// Price of import above that limit \[EUR/Wh\] (Python default 0.0).
    pub import_excess_eur_per_wh: f64,
    /// Most energy the battery can hold at the start of the tail \[Wh\]; `None` (the Python
    /// default) for the operating ceiling or the higher initial state of `battery`.
    pub highest_wh: Option<f64>,
    /// Inverters without a battery (Python default: none). Their power carries PV to the
    /// house and to the grid beside the inverter of the battery.
    pub pv_inverters: &'a [InverterParams],
}

/// Returns `capacities.get(rate, 0.0)` of a Python dict of float keys.
fn capacity_of(capacities: &[(f64, f64)], rate: f64) -> f64 {
    capacities
        .iter()
        .find(|(key, _)| *key == rate)
        .map_or(0.0, |&(_, capacity)| capacity)
}

/// Solves the finite tail once, backwards in time.
///
/// Port of `tailvalue.py:build_tail_value_curve`. Returns the tail value curve over
/// usable AC energy, with operating and continuation parts; without tail slots the values
/// are the continuation curve on the state grid (operating part 0) and there is no trace.
///
/// # Errors
///
/// - `ValueError("Tail forecasts must have equal lengths and contain only finite
///   values")`.
/// - What [`pack_storages`] returns for the battery, [`ValueCurve::value`] for the
///   continuation and [`solve_tail`] for the recursion.
pub fn build_tail_value_curve(args: &TailCurveArgs<'_>) -> Result<ValueCurve, Error> {
    let arrays = [
        args.prices_per_wh,
        args.load_wh,
        args.pv_wh,
        args.feed_in_per_wh,
    ];
    if arrays.iter().any(|a| a.len() != arrays[0].len())
        || arrays.iter().any(|a| !a.iter().all(|v| v.is_finite()))
    {
        return Err(Error::value(
            "Tail forecasts must have equal lengths and contain only finite values",
        ));
    }
    let battery = args.battery;
    let packed = pack_storages(std::slice::from_ref(battery), args.slot_duration_h, 1)?;
    let mut units = Vec::with_capacity(1 + args.pv_inverters.len());
    units.push(args.inverter.clone());
    units.extend(args.pv_inverters.iter().cloned());
    let inverters = pack_inverters(&units)?;
    let capacity = battery.capacity_wh;
    let min_soc_wh = battery.min_soc_pct / 100.0 * capacity;
    let highest_wh = args
        .highest_wh
        .unwrap_or_else(|| highest_soc_wh(battery, std::slice::from_ref(battery)));
    let grid_points = linspace_count(args.grid_points)?;
    let states = np::linspace(min_soc_wh, highest_wh, grid_points);
    let reference = reference_dc_to_ac_efficiency(args.inverter, args.slot_duration_h)?;
    let usable: Vec<f64> = states
        .iter()
        .map(|&state| (state - min_soc_wh) * battery.discharging_efficiency * reference)
        .collect();
    let continuation_values: Vec<f64> = usable
        .iter()
        .map(|&energy| args.continuation.value(energy))
        .collect::<Result<_, _>>()?;
    let export_rates = match args.grid_export_limit_w {
        Some(limit) if limit <= 0.0 => &[][..],
        _ => args.export_rates,
    };
    let rows = tail_actions(
        args.charge_rates,
        export_rates,
        args.direct_marketing,
        args.pv_charge_switchable,
        args.discharge_limit,
    );
    let columns = if args.export_capacity_by_rate_wh.is_some() {
        5
    } else {
        4
    };
    let mut table = Vec::with_capacity(rows.len() * columns);
    for &(dc, discharge, ac_rate, export_rate) in &rows {
        #[allow(clippy::cast_precision_loss, reason = "the flags 0 and 1")]
        table.extend([dc as f64, discharge, ac_rate, export_rate]);
        if let Some(capacities) = args.export_capacity_by_rate_wh {
            table.push(capacity_of(capacities, export_rate));
        }
    }
    let actions = NdArray::from_vec(&[rows.len(), columns], table).expect("rows of the columns");
    let constants = vec![
        args.slot_duration_h,
        1.0,
        if args.direct_marketing { 1.0 } else { 0.0 },
        args.grid_import_limit_w.unwrap_or(f64::NAN),
        args.grid_export_limit_w.unwrap_or(f64::NAN),
    ];
    let mut result_values = vec![0.0; grid_points];
    let mut result_operating = vec![0.0; grid_points];
    let mut result_continuation = vec![0.0; grid_points];
    let slots = arrays[0].len();
    let mut value_table = NdArray::try_filled(&[slots + 1, grid_points], 0.0)?;
    let mut trace = None;
    if slots == 0 {
        result_values.clone_from(&continuation_values);
        result_continuation.clone_from(&continuation_values);
    } else {
        let mut built = TailTrace {
            arrays: arrays.map(<[f64]>::to_vec),
            states,
            value_table: NdArray::try_filled(&[0, 0], 0.0)?,
            actions,
            constants,
            s_fields: packed.fields,
            s_tables: packed.tables,
            s_rates: packed.rates,
            i_fields: inverters.fields,
            curve_x: inverters.curve_x,
            curve_y: inverters.curve_y,
            capacity_wh: capacity,
            min_soc_wh,
            conversion: battery.discharging_efficiency * reference,
            slot_duration_h: args.slot_duration_h,
            import_excess_eur_per_wh: args.import_excess_eur_per_wh,
        };
        solve_tail(
            &built.inputs(),
            &built.states,
            &continuation_values,
            &mut result_values,
            &mut result_operating,
            &mut result_continuation,
            &mut value_table,
            args.import_excess_eur_per_wh,
        )?;
        built.value_table = value_table;
        trace = Some(built);
    }
    Ok(ValueCurve {
        energy_wh: usable,
        value_eur: result_values,
        operating_eur: result_operating,
        continuation_eur: result_continuation,
        clamp_at_zero: false,
        residual_energy_wh: 0.0,
        trace,
    })
}

/// Returns the number of values of `np.linspace(start, stop, num)` of floats, with numpy's
/// errors, before the grid is allocated (measured on numpy 2):
///
/// - a negative `num`: `ValueError("Number of samples, -1, must be non-negative.")`;
/// - `np.arange(0, num)` takes its length from the float of `num`. Of 2^63 (from
///   2^63 - 512 on) that does not fit, and it gives no values: setting the last one is
///   `IndexError("index -1 is out of bounds for axis 0 with size 0")`;
/// - more bytes than a signed 64 bit int counts: `ValueError("array is too big; ...")`;
/// - more than [`eos_numeric::MEMORY_BOUND`]: `Undefined`, where numpy raises
///   `MemoryError` or allocates, as this machine allows.
fn linspace_count(num: i64) -> Result<usize, Error> {
    if num < 0 {
        return Err(Error::value(format!(
            "Number of samples, {num}, must be non-negative."
        )));
    }
    #[allow(
        clippy::cast_precision_loss,
        reason = "numpy takes the float of the count"
    )]
    let length = num as f64;
    if length >= 9_223_372_036_854_775_808.0 {
        return Err(Error::index(
            "index -1 is out of bounds for axis 0 with size 0",
        ));
    }
    #[allow(
        clippy::cast_possible_truncation,
        clippy::cast_sign_loss,
        reason = "an integral float from 0 to below 2^63"
    )]
    let length = length as usize;
    // numpy's checks of the size; the array itself is the one `np::linspace` makes.
    NdArray::try_filled(&[length], 0.0)?;
    Ok(length)
}

/// Returns the name of a tail action as the former optimizer reported it.
///
/// Port of `tailvalue.py:action_name`.
#[must_use]
pub fn action_name(action: TailAction) -> &'static str {
    let (dc, discharge, ac_rate, export_rate) = action;
    name_of(dc != 0, discharge != 0.0, ac_rate, export_rate)
}

/// [`action_name`] of the truth values of the two flags.
fn name_of(dc: bool, discharge: bool, ac_rate: f64, export_rate: f64) -> &'static str {
    if export_rate > 0.0 {
        return "BATTERY_EXPORT";
    }
    if ac_rate > 0.0 {
        return "GRID_CHARGE";
    }
    if dc && discharge {
        return "SELF_CONSUMPTION";
    }
    if dc {
        return "PV_CHARGE_ONLY";
    }
    if discharge {
        return "DISCHARGE_ONLY";
    }
    "HOLD"
}

/// Returns `int()` of a Python float that holds a flag, as the integral float of the same
/// value: exact for every finite float, also beyond 64 bits (`int(1e20)`).
fn flag_of(value: f64) -> Result<f64, Error> {
    match int_of(value) {
        // NaN and the infinities: Python's errors.
        Err(error) if !value.is_finite() => Err(error),
        // `+ 0.0`: the int of -0.5 is 0, without a sign.
        _ => Ok(value.trunc() + 0.0),
    }
}

/// Returns `int()` of a Python float that holds a flag or an action number.
fn int_of(value: f64) -> Result<i64, Error> {
    py::int(value).ok_or_else(|| {
        if value.is_nan() {
            Error::value("cannot convert float NaN to integer")
        } else {
            Error::Model(eos_models::Error::Overflow(
                "cannot convert float infinity to integer".to_owned(),
            ))
        }
    })
}

/// Derives the optimal battery path of the tail from the value curve, forwards.
///
/// Port of `tailvalue.py:tail_plan`.
///
/// No new optimization: the path follows the decisions the backward recursion already
/// valued. It explains the lookahead and is never a control plan. A curve without trace
/// (not a lookahead curve, or one without tail slots) gives no slot. `energy_wh` is the
/// usable AC energy at the end of the control horizon, `control_horizon_hours` its length
/// (the first tail slot starts there).
///
/// # Errors
///
/// What [`replay_tail`] returns.
pub fn tail_plan(
    curve: &ValueCurve,
    energy_wh: f64,
    control_horizon_hours: f64,
) -> Result<Vec<TailPlanSlot>, Error> {
    let Some(trace) = curve.trace.as_ref() else {
        return Ok(Vec::new());
    };
    if trace.arrays[0].is_empty() {
        return Ok(Vec::new());
    }
    let [prices, loads, pvs, tariffs] = &trace.arrays;
    let slots = prices.len();
    // The conversion is positive where it divides.
    let start = trace.min_soc_wh
        + if trace.conversion > 0.0 {
            energy_wh / trace.conversion
        } else {
            0.0
        };
    let (Some(&lowest), Some(&highest)) = (trace.states.first(), trace.states.last()) else {
        return Err(Error::index(
            "index 0 is out of bounds for axis 0 with size 0",
        ));
    };
    let start = np::clip(start, lowest, highest);
    // `trace.actions.shape[0]`.
    let count = *trace
        .actions
        .shape()
        .first()
        .ok_or_else(Error::tuple_index)?;
    let mut steps = NdArray::try_filled(&[slots, RP_COLUMNS], 0.0)?;
    let mut candidates = NdArray::try_filled(&[slots, count], 0.0)?;
    replay_tail(
        &trace.inputs(),
        &trace.states,
        &trace.value_table,
        start,
        &mut steps,
        &mut candidates,
        trace.import_excess_eur_per_wh,
    )?;
    // `replay_tail` took the actions: they have two dimensions.
    let width = trace.actions.shape().get(1).copied().unwrap_or(0);
    // The flag as `flag_of` gives it: a Python int of any size. The discharge ceiling is a
    // float.
    let table: Vec<(f64, f64, f64, f64)> = (0..count)
        .map(|action| {
            let row = &trace.actions.as_slice()[action * width..(action + 1) * width];
            // `a[k]` of the row: numpy's IndexError behind its end.
            let item = |k: usize| -> Result<f64, Error> { Ok(row[numpy_index(k, width)?]) };
            Ok((flag_of(item(0)?)?, item(1)?, item(2)?, item(3)?))
        })
        .collect::<Result<_, Error>>()?;
    let names: Vec<&str> = table
        .iter()
        .map(|&(dc, discharge, ac_rate, export_rate)| {
            name_of(dc != 0.0, discharge != 0.0, ac_rate, export_rate)
        })
        .collect();
    let mut plan = Vec::with_capacity(slots);
    for slot in 0..slots {
        let row = &steps.as_slice()[slot * RP_COLUMNS..(slot + 1) * RP_COLUMNS];
        // `table[chosen]` of a Python list; the replay writes action numbers only.
        let chosen = usize::try_from(int_of(row[RP_ACTION])?)
            .ok()
            .filter(|&chosen| chosen < table.len())
            .ok_or_else(|| Error::index("list index out of range"))?;
        let (dc, discharge, ac_rate, export_rate) = table[chosen];
        let values = &candidates.as_slice()[slot * count..(slot + 1) * count];
        let best = values[chosen];
        // max() of (value, position) tuples: the largest value, of equal ones the last.
        let mut alternative: Option<(f64, usize)> = None;
        for (i, &value) in values.iter().enumerate() {
            if names[i] == names[chosen] || !value.is_finite() {
                continue;
            }
            match alternative {
                Some((other, _)) if value < other => {}
                _ => alternative = Some((value, i)),
            }
        }
        #[allow(clippy::cast_precision_loss, reason = "a slot number, exact")]
        let hour = slot as f64;
        // `float(pvs[slot])` and the others: numpy's IndexError for a shorter series, in
        // the order of the arguments.
        let pv_wh = pvs[numpy_index(slot, pvs.len())?];
        let load_wh = loads[numpy_index(slot, loads.len())?];
        let tariff = tariffs[numpy_index(slot, tariffs.len())?];
        plan.push(TailPlanSlot {
            slot: i64::try_from(slot).expect("a slot number"),
            hour_from_start: control_horizon_hours + hour * trace.slot_duration_h,
            action: names[chosen].to_owned(),
            alternative_action: alternative.map_or_else(String::new, |(_, i)| names[i].to_owned()),
            decision_margin_euro: alternative.map_or(0.0, |(value, _)| py::max(best - value, 0.0)),
            soc_start_percentage: row[RP_SOC_START_WH] / trace.capacity_wh * 100.0,
            soc_end_percentage: row[RP_SOC_END_WH] / trace.capacity_wh * 100.0,
            pv_wh,
            load_wh,
            grid_import_wh: row[RP_IMPORT],
            grid_export_wh: row[RP_EXPORT],
            battery_charge_wh: row[RP_CHARGE],
            battery_discharge_wh: row[RP_DISCHARGE],
            import_price_euro_per_kwh: prices[slot] * 1000.0,
            feed_in_tariff_euro_per_kwh: tariff * 1000.0,
            slot_value_euro: row[RP_REWARD],
            remaining_value_euro: row[RP_REMAINING],
            ac_charge_factor: ac_rate,
            dc_charge_allowed: dc,
            // `int(discharge > 0.0)`
            discharge_allowed: if discharge > 0.0 { 1.0 } else { 0.0 },
            battery_grid_export_factor: export_rate,
        });
    }
    Ok(plan)
}

/// Summarizes the forecasts and counts positive tariffs when battery sale is allowed.
///
/// Port of `tailvalue.py:tail_diagnostics`. `None` for a curve without trace or without
/// tail slots.
///
/// # Errors
///
/// numpy's errors of a trace whose arrays have other shapes than the ones
/// [`build_tail_value_curve`] makes: `ValueError` for no tariffs ("zero-size array to
/// reduction operation minimum which has no identity"), `IndexError` for actions of fewer
/// than two dimensions or of fewer than four columns.
pub fn tail_diagnostics(curve: &ValueCurve) -> Result<Option<TailDiagnostics>, Error> {
    let Some(trace) = curve.trace.as_ref() else {
        return Ok(None);
    };
    let [prices, _, _, tariffs] = &trace.arrays;
    if prices.is_empty() {
        return Ok(None);
    }
    let count = |values: &[f64], test: fn(f64) -> bool| {
        i64::try_from(values.iter().filter(|&&value| test(value)).count()).expect("a count")
    };
    let extreme = |value: Option<f64>, name: &str| {
        value.map(|value| value * 1000.0).ok_or_else(|| {
            Error::value(format!(
                "zero-size array to reduction operation {name} which has no identity"
            ))
        })
    };
    Ok(Some(TailDiagnostics {
        slots: i64::try_from(prices.len()).expect("a count"),
        slot_hours: trace.slot_duration_h,
        soc_grid_points: i64::try_from(trace.states.len()).expect("a count"),
        min_import_price_euro_per_kwh: extreme(np::min(prices), "minimum")?,
        max_import_price_euro_per_kwh: extreme(np::max(prices), "maximum")?,
        min_feed_in_tariff_euro_per_kwh: extreme(np::min(tariffs), "minimum")?,
        max_feed_in_tariff_euro_per_kwh: extreme(np::max(tariffs), "maximum")?,
        negative_import_price_slots: count(prices, |value| value < 0.0),
        positive_battery_export_slots: if sells(&trace.actions)? {
            count(tariffs, |value| value > 0.0)
        } else {
            0
        },
    }))
}

/// Returns `np.any(actions[:, 3] > 0.0)`: of an action table of two or more dimensions,
/// every element of the parts `actions[i, 3]`.
fn sells(actions: &NdArray<f64>) -> Result<bool, Error> {
    let shape = actions.shape();
    let [rows, columns, rest @ ..] = shape else {
        return Err(Error::index(format!(
            "too many indices for array: array is {}-dimensional, but 2 were indexed",
            shape.len()
        )));
    };
    if *columns <= 3 {
        return Err(Error::index(format!(
            "index 3 is out of bounds for axis 1 with size {columns}"
        )));
    }
    // No elements, and no part to look at: a product of the other dimensions could
    // exceed `usize` (an empty array made by compiled code).
    if actions.is_empty() {
        return Ok(false);
    }
    let part: usize = rest.iter().product();
    let values = actions.as_slice();
    Ok((0..*rows).any(|row| {
        let start = (row * columns + 3) * part;
        values[start..start + part].iter().any(|&value| value > 0.0)
    }))
}
