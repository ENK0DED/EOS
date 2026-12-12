//! Simulation of a plan: single run, partial run from a slot, and batch evaluation.
//!
//! Port of `akkudoktoreos/optimization/kernel/simulate.py`.

use eos_models::Error;
use eos_models::thermal as thm;
use eos_numeric::pyfmt::{float_fixed, shape_repr};
use eos_numeric::{NdArray, View2, np};

use crate::core::{self, BatchPlanArrays, KernelInputs, PlanArrays};
use crate::problem::{Plan, PlanningProblem};

/// State of the thermal devices at the start of a slot (for a simulation from there).
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalStart {
    /// Temperatures per thermal device.
    pub temperature_c: Vec<Vec<f64>>,
    /// Run share of each heat pump in the slot before (0 ... 1).
    pub share: Vec<f64>,
}

/// Trajectories of the thermal devices of a simulated plan.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalResult {
    /// First simulated slot.
    pub start_slot: usize,
    /// Per device `(slots - start_slot + 1, states)`: temperatures at the start of every
    /// simulated slot and after the last one \[°C\]; room first.
    pub temperature_c: Vec<NdArray<f64>>,
    /// `(devices, slots - start_slot)` heat power \[W\].
    pub heat_w: NdArray<f64>,
    /// Electric energy per slot \[Wh\] (also in the load of the house).
    pub electric_wh: NdArray<f64>,
    /// `(devices, slots - start_slot)` run share (heat over the highest heat of the slot).
    pub share: NdArray<f64>,
    /// Kelvin hours below the comfort minimum, per device.
    pub under_kh: Vec<f64>,
    /// Kelvin hours above the comfort maximum.
    pub over_kh: Vec<f64>,
    /// Kelvin hours below the protection minimum.
    pub protection_kh: Vec<f64>,
    /// Run share of each heat pump before `start_slot`.
    pub initial_share: Vec<f64>,
}

impl ThermalResult {
    /// Returns 1.0 where a slot switches the heat pump on (share from 0 to above 0).
    ///
    /// Derived from the run share for reporting; the start energy itself is the continuous
    /// ramp of the share, not this flag.
    #[must_use]
    pub fn started(&self) -> NdArray<f64> {
        let share = View2::of(&self.share);
        let mut started = NdArray::filled(self.share.shape(), 0.0);
        for device in 0..share.rows() {
            for index in 0..share.columns() {
                let before = if index == 0 {
                    self.initial_share[device]
                } else {
                    share[[device, index - 1]]
                };
                if share[[device, index]] > thm::RUN_TOLERANCE_W && before <= thm::RUN_TOLERANCE_W {
                    started[[device, index]] = 1.0;
                }
            }
        }
        started
    }

    /// Returns the thermal state at the start of `slot` (within the simulated range).
    ///
    /// # Errors
    ///
    /// `ValueError` if the slot is before the first simulated one or more than one behind
    /// the last.
    pub fn state_at(&self, slot: usize) -> Result<ThermalStart, Error> {
        let length = self.heat_w.shape()[1];
        let index = match slot.checked_sub(self.start_slot) {
            Some(index) if index <= length => index,
            _ => {
                return Err(Error::Value(format!(
                    "Slot {slot} is outside of the simulated thermal range."
                )));
            }
        };
        let share = (0..self.heat_w.shape()[0])
            .map(|device| {
                if index > 0 {
                    self.share[[device, index - 1]]
                } else {
                    self.initial_share[device]
                }
            })
            .collect();
        let temperature_c = self
            .temperature_c
            .iter()
            .map(|trajectory| View2::of(trajectory).row(index).to_vec())
            .collect();
        Ok(ThermalStart {
            temperature_c,
            share,
        })
    }
}

/// Time series and totals of a simulated plan.
///
/// Per-slot arrays cover the simulated slots `start_slot ... slots - 1`. Device arrays are
/// ordered batteries first, then vehicles, shape `(devices, slots)`.
#[derive(Debug, Clone, PartialEq)]
pub struct SimulationResult {
    /// First simulated slot.
    pub start_slot: usize,
    /// Total load \[Wh\], including appliances, vehicle charging and grid charging.
    pub load_wh: Vec<f64>,
    /// Grid import \[Wh\].
    pub grid_import_wh: Vec<f64>,
    /// Grid feed-in \[Wh\].
    pub grid_export_wh: Vec<f64>,
    /// Import cost plus storage cost per slot \[EUR\].
    pub cost_eur: Vec<f64>,
    /// Feed-in revenue per slot \[EUR\].
    pub revenue_eur: Vec<f64>,
    /// Conversion, charging, curtailment and unpaid feed-in losses \[Wh\].
    pub losses_wh: Vec<f64>,
    /// Appliance load \[Wh\].
    pub appliance_wh: Vec<f64>,
    /// Import price \[EUR/Wh\].
    pub import_price_per_wh: Vec<f64>,
    /// Feed-in tariff \[EUR/Wh\].
    pub feed_in_tariff_per_wh: Vec<f64>,
    /// Import above the grid connection limit per slot \[Wh\] (0 without limit).
    pub import_excess_wh: Vec<f64>,
    /// Feed-in the inverter curtailed because of the feed-in limit \[Wh\].
    pub export_curtailed_wh: Vec<f64>,
    /// Sources minus sinks per slot; zero up to rounding.
    pub energy_balance_residual_wh: Vec<f64>,
    /// Charging losses of the vehicles \[Wh\].
    pub vehicle_loss_wh: Vec<f64>,
    /// Battery state of charge at the start of each slot \[%\].
    pub soc_pct: NdArray<f64>,
    /// Vehicle state of charge at the start of each slot \[%\].
    pub vehicle_soc_pct: NdArray<f64>,
    /// Storage state of charge at the start of each slot \[Wh\], batteries then vehicles.
    pub soc_wh: NdArray<f64>,
    /// Net battery power at the DC side, positive charging \[W\].
    pub battery_power_w: NdArray<f64>,
    /// Energy the batteries deliver at the AC side \[Wh\].
    pub battery_discharge_ac_wh: NdArray<f64>,
    /// Raw energy batteries take from PV surplus \[Wh\].
    pub battery_pv_charge_wh: NdArray<f64>,
    /// AC energy drawn from the grid to charge batteries \[Wh\].
    pub battery_grid_charge_ac_wh: NdArray<f64>,
    /// Vehicle charge power at the vehicle side \[W\].
    pub vehicle_power_w: NdArray<f64>,
    /// Raw charge energy per storage and slot \[Wh\].
    pub charge_raw_wh: NdArray<f64>,
    /// Stored charge energy per storage and slot \[Wh\].
    pub charge_stored_wh: NdArray<f64>,
    /// Energy taken from each storage per slot \[Wh\].
    pub discharge_raw_wh: NdArray<f64>,
    /// Energy delivered at the DC side per storage and slot \[Wh\].
    pub discharge_dc_wh: NdArray<f64>,
    /// State of charge of the storages after the last slot \[Wh\].
    pub final_soc_wh: Vec<f64>,
    /// Sum of `cost_eur`.
    pub total_cost_eur: f64,
    /// Sum of `revenue_eur`.
    pub total_revenue_eur: f64,
    /// Cost minus revenue (the objective of the former simulation).
    pub total_balance_eur: f64,
    /// Sum of `losses_wh`.
    pub total_losses_wh: f64,
    /// Sum of `import_excess_wh`.
    pub total_import_excess_wh: f64,
    /// Sum of `export_curtailed_wh`.
    pub total_export_curtailed_wh: f64,
    /// Trajectories of the thermal devices, `None` without thermal devices.
    pub thermal: Option<ThermalResult>,
}

/// Returns the state of charge of all storages at slot 0 \[Wh\], batteries then vehicles.
///
/// # Errors
///
/// What [`PlanningProblem::kernel_arrays`] returns.
pub fn initial_state(problem: &PlanningProblem) -> Result<Vec<f64>, Error> {
    Ok(problem.kernel_arrays()?.initial_soc_wh.clone())
}

/// Validates a plan and returns its arrays as the kernel takes them.
///
/// Port of `simulate.py:_plan_arrays`.
///
/// # Errors
///
/// What [`Plan::validate`] returns.
pub fn plan_arrays<'a>(problem: &PlanningProblem, plan: &'a Plan) -> Result<PlanArrays<'a>, Error> {
    plan.validate(problem)?;
    Ok(PlanArrays {
        plan_grid_charge: View2::of(&plan.battery_grid_charge),
        plan_discharge_limit: View2::of(&plan.battery_discharge_limit),
        plan_pv_charge: View2::of(&plan.battery_pv_charge),
        plan_export: View2::of(&plan.battery_export),
        plan_vehicle_charge: View2::of(&plan.vehicle_charge),
        plan_starts: View2::of(&plan.appliance_starts),
    })
}

/// Returns the state of the thermal devices at slot 0.
#[must_use]
pub fn initial_thermal_state(problem: &PlanningProblem) -> ThermalStart {
    ThermalStart {
        temperature_c: problem
            .thermal
            .iter()
            .map(|unit| unit.initial_temperature_c.clone())
            .collect(),
        share: problem
            .thermal
            .iter()
            .map(|unit| if unit.initial_running { 1.0 } else { 0.0 })
            .collect(),
    }
}

/// Simulates the thermal devices of a plan from `start_slot` on.
///
/// `start` is the state at `start_slot`; the Python default `None` is the state of the
/// problem at slot 0.
///
/// # Errors
///
/// `ValueError` if a heat power lies outside the operating table of its slot, if a later
/// start has no start state, and if the start is behind the horizon (numpy's "negative
/// dimensions are not allowed").
///
/// # Panics
///
/// If the plan or the start state has no entry for a device, or another number of slots
/// or states than the device (Python raises `IndexError` or reads other memory in compiled
/// code); [`simulate`] validates the plan before.
pub fn simulate_thermal(
    problem: &PlanningProblem,
    plan: &Plan,
    start_slot: usize,
    start: Option<&ThermalStart>,
) -> Result<ThermalResult, Error> {
    let slots = problem.slots();
    let devices = problem.thermal.len();
    let initial;
    let start = match start {
        Some(start) => start,
        None => {
            if start_slot != 0 {
                return Err(Error::Value(
                    "A thermal simulation from a later slot needs its start state.".to_owned(),
                ));
            }
            initial = initial_thermal_state(problem);
            &initial
        }
    };
    let Some(length) = slots.checked_sub(start_slot) else {
        return Err(Error::Value(
            "negative dimensions are not allowed".to_owned(),
        ));
    };
    let mut temperatures = Vec::with_capacity(devices);
    let mut heat = NdArray::filled(&[devices, length], 0.0);
    let mut electric = NdArray::filled(&[devices, length], 0.0);
    let mut share = NdArray::filled(&[devices, length], 0.0);
    let mut under_kh = vec![0.0; devices];
    let mut over_kh = vec![0.0; devices];
    let mut protection_kh = vec![0.0; devices];
    for (device, unit) in problem.thermal.iter().enumerate() {
        let mut trajectory = NdArray::filled(&[length + 1, unit.states()], 0.0);
        let heat_row = View2::of(&plan.thermal_heat_w).row(device);
        let row = device * length..(device + 1) * length;
        let status = thm::run_thermal(
            &unit.arrays(),
            start_slot,
            &start.temperature_c[device],
            start.share[device],
            heat_row,
            &mut trajectory,
            &mut electric.as_mut_slice()[row.clone()],
            &mut share.as_mut_slice()[row.clone()],
        );
        if status != thm::STATUS_OK {
            return Err(Error::Value(format!(
                "Thermal device {device}: the heat {} W of slot {} is outside of its operating \
                 table.",
                float_fixed(heat_row[status - 1], 1),
                status - 1
            )));
        }
        let mut measures = [0.0; 3];
        thm::comfort_hours(
            &trajectory,
            start_slot,
            &unit.comfort_min_c,
            &unit.comfort_max_c,
            &unit.protection_min_c,
            &unit.slot_hours,
            &unit.under_weight,
            &mut measures,
        );
        [under_kh[device], over_kh[device], protection_kh[device]] = measures;
        temperatures.push(trajectory);
        heat.as_mut_slice()[row].copy_from_slice(&heat_row[start_slot..]);
    }
    Ok(ThermalResult {
        start_slot,
        temperature_c: temperatures,
        heat_w: heat,
        electric_wh: electric,
        share,
        under_kh,
        over_kh,
        protection_kh,
        initial_share: start.share.clone(),
    })
}

/// Returns the electricity of all thermal devices per slot of the whole horizon \[Wh\].
///
/// # Panics
///
/// If the result does not cover the slots from its start slot to the end of the horizon.
#[must_use]
pub fn thermal_load_wh(problem: &PlanningProblem, result: &ThermalResult) -> Vec<f64> {
    let mut load = vec![0.0; problem.slots()];
    load[result.start_slot..].copy_from_slice(&np::sum_axis0(&result.electric_wh));
    load
}

/// Returns what is given to the kernel: the arguments of `run_plan` from `constants` to
/// `pinned`.
///
/// Port of `simulate.py:_kernel_arguments`. `load` replaces the base load of the problem;
/// the Python default is `None`.
///
/// # Errors
///
/// What [`PlanningProblem::kernel_arrays`] returns.
pub fn kernel_arguments<'a>(
    problem: &'a PlanningProblem,
    load: Option<&'a [f64]>,
) -> Result<KernelInputs<'a>, Error> {
    let data = problem.kernel_arrays()?;
    Ok(KernelInputs {
        constants: &data.constants,
        pv: &problem.pv_wh,
        load: load.unwrap_or(&problem.load_wh),
        price: &problem.import_price_per_wh,
        tariff: &problem.feed_in_tariff_per_wh,
        load_axis: data.load_axis,
        load_levels: data.load_levels,
        load_values: data.load_values,
        s_fields: &data.storage_fields,
        s_tables: &data.storage_tables,
        s_rates: &data.storage_rates,
        s_available: &data.storage_available,
        s_floor: &data.storage_floor,
        batteries: problem.batteries.len(),
        i_fields: &data.inverter_fields,
        curve_x: &data.curve_x,
        curve_y: &data.curve_y,
        run_energy: &data.run_energy,
        run_slots: &data.run_slots,
        pinned: &data.pinned,
    })
}

/// Returns the base load of the problem plus the electricity of the thermal devices.
fn load_with_thermal(problem: &PlanningProblem, thermal: &ThermalResult) -> Vec<f64> {
    problem
        .load_wh
        .iter()
        .zip(thermal_load_wh(problem, thermal))
        .map(|(&base, heat)| base + heat)
        .collect()
}

/// Returns the rows `first .. last` of one result row of the device array:
/// `device[first:last, row]`.
fn device_rows(device: &NdArray<f64>, first: usize, last: usize, row: usize) -> NdArray<f64> {
    let length = device.shape()[2];
    let mut values = Vec::with_capacity((last - first) * length);
    for storage in first..last {
        for index in 0..length {
            values.push(device[[storage, row, index]]);
        }
    }
    NdArray::from_vec(&[last - first, length], values).expect("rows times length values")
}

/// Returns one row of the series array: `series[row]`.
fn series_row(series: &NdArray<f64>, row: usize) -> Vec<f64> {
    View2::of(series).row(row).to_vec()
}

/// Simulates a plan from `start_slot` on.
///
/// - `problem`: the planning task.
/// - `plan`: the decisions; arrays cover the whole horizon, only slots from `start_slot`
///   on are used.
/// - `start_slot`: first simulated slot; slot 0 uses `first_slot_fraction`. The Python
///   default is 0.
/// - `initial_soc_wh`: state of charge of all storages (batteries then vehicles) at the
///   start of `start_slot` \[Wh\]. `None`: the initial state of the problem, which is only
///   the state at slot 0.
/// - `initial_thermal`: state of the thermal devices at the start of `start_slot`; needed
///   for a later start when the problem has thermal devices.
/// - `slot_soc_wh`: reference storage state of shape `(storages, slots - start_slot)`.
///   With it, each slot starts from the reference state and is evaluated independently.
///
/// Returns the time series from `start_slot` on, the totals and the final state.
///
/// # Errors
///
/// `ValueError` with the message of the reference: a start slot behind the horizon, a
/// later start without its state, a state or a plan of another shape than the problem
/// gives, a heat outside the operating table. `ZeroDivisionError` where the kernel divides
/// by zero, and what [`PlanningProblem::kernel_arrays`] returns.
pub fn simulate(
    problem: &PlanningProblem,
    plan: &Plan,
    start_slot: usize,
    initial_soc_wh: Option<&[f64]>,
    initial_thermal: Option<&ThermalStart>,
    slot_soc_wh: Option<&NdArray<f64>>,
) -> Result<SimulationResult, Error> {
    let slots = problem.slots();
    if start_slot > slots {
        return Err(Error::Value(format!(
            "start_slot {start_slot} is outside of 0 ... {slots}."
        )));
    }
    let mut soc = match initial_soc_wh {
        Some(soc) => soc.to_vec(),
        None => {
            if start_slot != 0 {
                return Err(Error::Value(
                    "A simulation from a later slot needs initial_soc_wh.".to_owned(),
                ));
            }
            initial_state(problem)?
        }
    };
    let batteries = problem.batteries.len();
    let storages = batteries + problem.vehicles.len();
    if soc.len() != storages {
        return Err(Error::Value(format!(
            "initial_soc_wh needs {storages} values, got shape {}.",
            shape_repr(&[soc.len()])
        )));
    }
    let length = slots - start_slot;
    if let Some(reference) = slot_soc_wh
        && reference.shape() != [storages, length].as_slice()
    {
        return Err(Error::Value(format!(
            "slot_soc_wh needs shape {}, got {}.",
            shape_repr(&[storages, length]),
            shape_repr(reference.shape())
        )));
    }
    let mut series = NdArray::filled(&[core::N_SERIES, length], 0.0);
    let mut device = NdArray::filled(&[storages, core::N_DEVICE, length], 0.0);
    let mut totals = [0.0; core::N_TOTALS];
    let plan_arrays = plan_arrays(problem, plan)?;
    let mut thermal = None;
    let mut load = None;
    if !problem.thermal.is_empty() {
        let result = simulate_thermal(problem, plan, start_slot, initial_thermal)?;
        load = Some(load_with_thermal(problem, &result));
        thermal = Some(result);
    }
    let arguments = kernel_arguments(problem, load.as_deref())?;
    core::run_plan(
        start_slot,
        &mut soc,
        &arguments,
        &plan_arrays,
        &mut series,
        &mut device,
        &mut totals,
        slot_soc_wh,
        f64::INFINITY,
    )?;
    let slot_h = problem.slot_duration_h;
    let mut hours = vec![slot_h * 1.0; length];
    if start_slot == 0 && length > 0 {
        hours[0] = slot_h * problem.first_slot_fraction;
    }
    // Power at the storage side: raw energy of the slot over the simulated hours.
    let mut battery_power_w = NdArray::filled(&[batteries, length], 0.0);
    for battery in 0..batteries {
        for index in 0..length {
            let net_battery_wh = device[[battery, core::DV_CHARGE_RAW, index]]
                - device[[battery, core::DV_DISCHARGE_RAW, index]];
            battery_power_w[[battery, index]] = net_battery_wh / hours[index];
        }
    }
    let mut vehicle_power_w = device_rows(&device, batteries, storages, core::DV_CHARGE_RAW);
    for vehicle in 0..storages - batteries {
        for index in 0..length {
            vehicle_power_w[[vehicle, index]] /= hours[index];
        }
    }
    Ok(SimulationResult {
        start_slot,
        load_wh: series_row(&series, core::SR_LOAD),
        grid_import_wh: series_row(&series, core::SR_IMPORT),
        grid_export_wh: series_row(&series, core::SR_FEED_IN),
        cost_eur: series_row(&series, core::SR_COST),
        revenue_eur: series_row(&series, core::SR_REVENUE),
        losses_wh: series_row(&series, core::SR_LOSSES),
        appliance_wh: series_row(&series, core::SR_APPLIANCE),
        import_price_per_wh: problem.import_price_per_wh[start_slot..].to_vec(),
        feed_in_tariff_per_wh: problem.feed_in_tariff_per_wh[start_slot..].to_vec(),
        import_excess_wh: series_row(&series, core::SR_IMPORT_EXCESS),
        export_curtailed_wh: series_row(&series, core::SR_EXPORT_CURTAILED),
        energy_balance_residual_wh: series_row(&series, core::SR_BALANCE_RESIDUAL),
        vehicle_loss_wh: series_row(&series, core::SR_VEHICLE_LOSS),
        soc_pct: device_rows(&device, 0, batteries, core::DV_SOC_PCT),
        vehicle_soc_pct: device_rows(&device, batteries, storages, core::DV_SOC_PCT),
        soc_wh: device_rows(&device, 0, storages, core::DV_SOC_WH),
        battery_power_w,
        battery_discharge_ac_wh: device_rows(&device, 0, batteries, core::DV_DISCHARGE_AC),
        battery_pv_charge_wh: device_rows(&device, 0, batteries, core::DV_PV_CHARGE_RAW),
        battery_grid_charge_ac_wh: device_rows(&device, 0, batteries, core::DV_GRID_CHARGE_AC),
        vehicle_power_w,
        charge_raw_wh: device_rows(&device, 0, storages, core::DV_CHARGE_RAW),
        charge_stored_wh: device_rows(&device, 0, storages, core::DV_CHARGE_STORED),
        discharge_raw_wh: device_rows(&device, 0, storages, core::DV_DISCHARGE_RAW),
        discharge_dc_wh: device_rows(&device, 0, storages, core::DV_DISCHARGE_DC),
        final_soc_wh: soc,
        total_cost_eur: totals[core::TO_COST],
        total_revenue_eur: totals[core::TO_REVENUE],
        total_balance_eur: totals[core::TO_BALANCE],
        total_losses_wh: totals[core::TO_LOSSES],
        total_import_excess_wh: totals[core::TO_IMPORT_EXCESS],
        total_export_curtailed_wh: totals[core::TO_EXPORT_CURTAILED],
        thermal,
    })
}

/// Totals of many plans; every array has one entry per plan.
#[derive(Debug, Clone, PartialEq)]
pub struct BatchResult {
    /// Cost per plan \[EUR\].
    pub total_cost_eur: Vec<f64>,
    /// Revenue per plan \[EUR\].
    pub total_revenue_eur: Vec<f64>,
    /// Cost minus revenue per plan \[EUR\].
    pub total_balance_eur: Vec<f64>,
    /// Losses per plan \[Wh\].
    pub total_losses_wh: Vec<f64>,
    /// Import above the connection limit per plan \[Wh\].
    pub total_import_excess_wh: Vec<f64>,
    /// Feed-in curtailed by the feed-in limit per plan \[Wh\].
    pub total_export_curtailed_wh: Vec<f64>,
}

/// Returns whether two arrays have the same shape and elements, like `np.array_equal`: a
/// NaN equals nothing.
fn array_equal(left: &NdArray<f64>, right: &NdArray<f64>) -> bool {
    left.shape() == right.shape()
        && left
            .as_slice()
            .iter()
            .zip(right.as_slice())
            .all(|(a, b)| a == b)
}

/// Returns the load of the house for a batch whose plans share their heat plans.
///
/// The load is the base load without thermal devices and, with them, the base load plus
/// their electricity. `None` if the plans differ in their heat plans (each then needs its
/// own load).
///
/// # Errors
///
/// What [`simulate_thermal`] returns for the first plan.
pub fn shared_thermal_load(
    problem: &PlanningProblem,
    plans: &[Plan],
) -> Result<Option<Vec<f64>>, Error> {
    let Some((first, others)) = plans.split_first() else {
        return Ok(Some(problem.load_wh.clone()));
    };
    if problem.thermal.is_empty() {
        return Ok(Some(problem.load_wh.clone()));
    }
    if others
        .iter()
        .any(|plan| !array_equal(&plan.thermal_heat_w, &first.thermal_heat_w))
    {
        return Ok(None);
    }
    let result = simulate_thermal(problem, first, 0, None)?;
    Ok(Some(load_with_thermal(problem, &result)))
}

/// Simulates many plans from slot 0 and returns their totals.
///
/// The totals equal those of [`simulate`] for each plan.
///
/// # Errors
///
/// What [`simulate`] returns for a plan.
pub fn simulate_batch(problem: &PlanningProblem, plans: &[Plan]) -> Result<BatchResult, Error> {
    let count = plans.len();
    let batteries = problem.batteries.len();
    let vehicles = problem.vehicles.len();
    let slots = problem.slots();
    let arrays: Vec<PlanArrays<'_>> = plans
        .iter()
        .map(|plan| plan_arrays(problem, plan))
        .collect::<Result<_, _>>()?;
    let cycles = arrays
        .iter()
        .map(|plan| plan.plan_starts.columns())
        .max()
        .unwrap_or(1);
    let Some(load) = shared_thermal_load(problem, plans)? else {
        let singles: Vec<SimulationResult> = plans
            .iter()
            .map(|plan| simulate(problem, plan, 0, None, None, None))
            .collect::<Result<_, _>>()?;
        let column = |total: fn(&SimulationResult) -> f64| singles.iter().map(total).collect();
        return Ok(BatchResult {
            total_cost_eur: column(|result| result.total_cost_eur),
            total_revenue_eur: column(|result| result.total_revenue_eur),
            total_balance_eur: column(|result| result.total_balance_eur),
            total_losses_wh: column(|result| result.total_losses_wh),
            total_import_excess_wh: column(|result| result.total_import_excess_wh),
            total_export_curtailed_wh: column(|result| result.total_export_curtailed_wh),
        });
    };
    // np.stack of one array of every plan: (plans, rows, slots).
    let stack = |views: Vec<View2<'_, f64>>, rows: usize| {
        let mut stacked = NdArray::filled(&[count, rows, slots], 0.0);
        let size = rows * slots;
        for (position, view) in views.iter().enumerate() {
            for row in 0..rows {
                let offset = position * size + row * slots;
                stacked.as_mut_slice()[offset..offset + slots].copy_from_slice(view.row(row));
            }
        }
        stacked
    };
    let width = cycles.max(1);
    let mut starts = NdArray::filled(&[count, problem.appliances.len(), width], -1_i64);
    for (position, plan) in arrays.iter().enumerate() {
        for appliance in 0..problem.appliances.len() {
            for (cycle, &start) in plan.plan_starts.row(appliance).iter().enumerate() {
                starts[[position, appliance, cycle]] = start;
            }
        }
    }
    let mut totals = NdArray::filled(&[count, core::N_TOTALS], 0.0);
    let arguments = kernel_arguments(problem, Some(&load))?;
    let batch = BatchPlanArrays {
        plans_grid_charge: &stack(
            arrays.iter().map(|plan| plan.plan_grid_charge).collect(),
            batteries,
        ),
        plans_discharge_limit: &stack(
            arrays
                .iter()
                .map(|plan| plan.plan_discharge_limit)
                .collect(),
            batteries,
        ),
        plans_pv_charge: &stack(
            arrays.iter().map(|plan| plan.plan_pv_charge).collect(),
            batteries,
        ),
        plans_export: &stack(
            arrays.iter().map(|plan| plan.plan_export).collect(),
            batteries,
        ),
        plans_vehicle_charge: &stack(
            arrays.iter().map(|plan| plan.plan_vehicle_charge).collect(),
            vehicles,
        ),
        plans_starts: &starts,
    };
    core::run_batch(&initial_state(problem)?, &arguments, &batch, &mut totals)?;
    let column = |total: usize| (0..count).map(|plan| totals[[plan, total]]).collect();
    Ok(BatchResult {
        total_cost_eur: column(core::TO_COST),
        total_revenue_eur: column(core::TO_REVENUE),
        total_balance_eur: column(core::TO_BALANCE),
        total_losses_wh: column(core::TO_LOSSES),
        total_import_excess_wh: column(core::TO_IMPORT_EXCESS),
        total_export_curtailed_wh: column(core::TO_EXPORT_CURTAILED),
    })
}
