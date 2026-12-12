//! Simulation of a plan: single run, partial run from a slot, and batch evaluation.
//!
//! Port of `akkudoktoreos/optimization/kernel/simulate.py`.

use eos_models::Error;
use eos_models::error::numpy_index;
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
///
/// The arrays belong together: `heat_w`, `electric_wh` and `share` have the same shape
/// `(devices, slots - start_slot)`, there is one trajectory of `slots - start_slot + 1`
/// rows per device, and one value per device in the Kelvin hours. [`ThermalResult::new`]
/// checks that, and the fields are read through the methods of their names. (The Python
/// dataclass takes any arrays and fails later, in numpy; a value of this type cannot be
/// inconsistent in these fields.)
///
/// `initial_share` is not checked: [`simulate_thermal`] hands on the run shares of its
/// start state as they are, like the reference, also when they are more or fewer than the
/// devices. [`ThermalResult::started`] and [`ThermalResult::state_at`] then fail as in
/// Python.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalResult {
    start_slot: usize,
    temperature_c: Vec<NdArray<f64>>,
    heat_w: NdArray<f64>,
    electric_wh: NdArray<f64>,
    share: NdArray<f64>,
    under_kh: Vec<f64>,
    over_kh: Vec<f64>,
    protection_kh: Vec<f64>,
    initial_share: Vec<f64>,
}

/// The fields of a [`ThermalResult`], as [`ThermalResult::new`] takes them: the arguments
/// of the Python constructor.
#[derive(Debug, Clone, PartialEq)]
pub struct ThermalResultArgs {
    /// First simulated slot.
    pub start_slot: usize,
    /// Per device `(slots - start_slot + 1, states)`: temperatures at the start of every
    /// simulated slot and after the last one \[°C\]; room first.
    pub temperature_c: Vec<NdArray<f64>>,
    /// `(devices, slots - start_slot)` heat power \[W\].
    pub heat_w: NdArray<f64>,
    /// Electric energy per slot \[Wh\] (also in the load of the house).
    pub electric_wh: NdArray<f64>,
    /// `(devices, slots - start_slot)` run share: the part of the slot the compressor
    /// runs, heat over the heat of the first operating point, at most 1.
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

/// Fields of a [`ThermalResult`] that do not belong together; the text says which.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ThermalResultError(String);

impl std::fmt::Display for ThermalResultError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ThermalResultError {}

/// The constructor and the fields of `simulate.py:ThermalResult`, each field under its
/// name, and its two methods.
impl ThermalResult {
    /// Returns the result of the given fields.
    ///
    /// The constructor of `simulate.py:ThermalResult`. The reference takes any arrays;
    /// this one refuses fields that do not belong together.
    ///
    /// # Errors
    ///
    /// If `heat_w` does not have two dimensions, `electric_wh` or `share` another shape, the
    /// trajectories or the Kelvin hours another number of devices, or a trajectory not one
    /// row per simulated slot and one more.
    pub fn new(args: ThermalResultArgs) -> Result<Self, ThermalResultError> {
        let &[devices, length] = args.heat_w.shape() else {
            return Err(ThermalResultError(format!(
                "heat_w has shape {}, expected (devices, slots)",
                shape_repr(args.heat_w.shape())
            )));
        };
        for (name, array) in [("electric_wh", &args.electric_wh), ("share", &args.share)] {
            if array.shape() != args.heat_w.shape() {
                return Err(ThermalResultError(format!(
                    "{name} has shape {}, heat_w {}",
                    shape_repr(array.shape()),
                    shape_repr(args.heat_w.shape())
                )));
            }
        }
        for (name, count) in [
            ("temperature_c", args.temperature_c.len()),
            ("under_kh", args.under_kh.len()),
            ("over_kh", args.over_kh.len()),
            ("protection_kh", args.protection_kh.len()),
        ] {
            if count != devices {
                return Err(ThermalResultError(format!(
                    "{name} has {count} entries, heat_w {devices} devices"
                )));
            }
        }
        for trajectory in &args.temperature_c {
            let rows = match *trajectory.shape() {
                [rows, _] => Some(rows),
                _ => None,
            };
            if rows != length.checked_add(1) {
                return Err(ThermalResultError(format!(
                    "a trajectory has shape {}, expected {} rows of states",
                    shape_repr(trajectory.shape()),
                    length.saturating_add(1)
                )));
            }
        }
        Ok(Self {
            start_slot: args.start_slot,
            temperature_c: args.temperature_c,
            heat_w: args.heat_w,
            electric_wh: args.electric_wh,
            share: args.share,
            under_kh: args.under_kh,
            over_kh: args.over_kh,
            protection_kh: args.protection_kh,
            initial_share: args.initial_share,
        })
    }

    /// Returns the first simulated slot.
    #[must_use]
    pub fn start_slot(&self) -> usize {
        self.start_slot
    }

    /// Returns per device `(slots - start_slot + 1, states)`: temperatures at the start of
    /// every simulated slot and after the last one \[°C\]; room first.
    #[must_use]
    pub fn temperature_c(&self) -> &[NdArray<f64>] {
        &self.temperature_c
    }

    /// Returns `(devices, slots - start_slot)` heat power \[W\].
    #[must_use]
    pub fn heat_w(&self) -> &NdArray<f64> {
        &self.heat_w
    }

    /// Returns the electric energy per device and slot \[Wh\] (also in the load of the
    /// house).
    #[must_use]
    pub fn electric_wh(&self) -> &NdArray<f64> {
        &self.electric_wh
    }

    /// Returns `(devices, slots - start_slot)` run share: the part of the slot the
    /// compressor runs, heat over the heat of the first operating point, at most 1.
    #[must_use]
    pub fn share(&self) -> &NdArray<f64> {
        &self.share
    }

    /// Returns the Kelvin hours below the comfort minimum, per device.
    #[must_use]
    pub fn under_kh(&self) -> &[f64] {
        &self.under_kh
    }

    /// Returns the Kelvin hours above the comfort maximum, per device.
    #[must_use]
    pub fn over_kh(&self) -> &[f64] {
        &self.over_kh
    }

    /// Returns the Kelvin hours below the protection minimum, per device.
    #[must_use]
    pub fn protection_kh(&self) -> &[f64] {
        &self.protection_kh
    }

    /// Returns the run share of each heat pump before `start_slot`.
    #[must_use]
    pub fn initial_share(&self) -> &[f64] {
        &self.initial_share
    }

    /// Returns 1.0 where a slot switches the heat pump on: its run share is above the
    /// tolerance (1e-5) and that of the slot before is not.
    ///
    /// Port of `simulate.py:ThermalResult.started`.
    ///
    /// Derived from the run share for reporting; the start energy itself is the continuous
    /// ramp of the share, not this flag.
    ///
    /// # Errors
    ///
    /// `ValueError` of `np.concatenate` if `initial_share` does not have one value per
    /// device.
    pub fn started(&self) -> Result<NdArray<f64>, Error> {
        let share = View2::of(&self.share);
        if self.initial_share.len() != share.rows() {
            return Err(Error::Value(format!(
                "all the input array dimensions except for the concatenation axis must match \
                 exactly, but along dimension 0, the array at index 0 has size {} and the \
                 array at index 1 has size {}",
                self.initial_share.len(),
                share.rows()
            )));
        }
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
        Ok(started)
    }

    /// Returns the thermal state at the start of `slot` (within the simulated range).
    ///
    /// Port of `simulate.py:ThermalResult.state_at`.
    ///
    /// # Errors
    ///
    /// `ValueError` if the slot is before the first simulated one or more than one behind
    /// the last. `IndexError` ("tuple index out of range") for the first simulated slot if
    /// `initial_share` has fewer values than there are devices.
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
                    Ok(self.share[[device, index - 1]])
                } else {
                    self.initial_share
                        .get(device)
                        .copied()
                        .ok_or_else(tuple_index_error)
                }
            })
            .collect::<Result<_, _>>()?;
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

/// Time series and totals of a simulated plan: `simulate.py:SimulationResult`.
///
/// Per-slot arrays cover the simulated slots `start_slot ... slots - 1`. Device arrays are
/// ordered batteries first, then vehicles, shape `(devices, slots)`.
///
/// Every array is the result's own. In the reference `import_price_per_wh` and
/// `feed_in_tariff_per_wh` are views of the arrays of the problem (a write to them changes
/// the problem), and the device arrays are views of one array; nothing in
/// `src/akkudoktoreos` writes to them. See "What the port does differently" in
/// `rust/PORTING.md`.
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
/// Port of `simulate.py:initial_state`.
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
///
/// Port of `simulate.py:initial_thermal_state`.
#[must_use]
pub fn initial_thermal_state(problem: &PlanningProblem) -> ThermalStart {
    ThermalStart {
        temperature_c: problem
            .thermal
            .iter()
            .map(|unit| unit.initial_temperature_c().to_vec())
            .collect(),
        share: problem
            .thermal
            .iter()
            .map(|unit| if unit.initial_running() { 1.0 } else { 0.0 })
            .collect(),
    }
}

/// Returns `plan.thermal_heat_w[device]` as a one-dimensional array, like
/// `np.ascontiguousarray` makes it: the row of a table, or the one value of a
/// one-dimensional plan. `None` for an entry of more dimensions, which the reference only
/// refuses when it calls the compiled function ([`heat_plan_typing_error`]).
fn heat_row(heat_w: &NdArray<f64>, device: usize) -> Result<Option<Vec<f64>>, Error> {
    match *heat_w.shape() {
        [] => Err(Error::Index(
            "too many indices for array: array is 0-dimensional, but 1 were indexed".to_owned(),
        )),
        [length] => {
            numpy_index(device, length, 0)?;
            Ok(Some(vec![heat_w[[device]]]))
        }
        [rows, _] => {
            numpy_index(device, rows, 0)?;
            Ok(Some(View2::of(heat_w).row(device).to_vec()))
        }
        [rows, ..] => {
            numpy_index(device, rows, 0)?;
            Ok(None)
        }
    }
}

/// Returns the error for a heat plan whose entry of a device has more than one dimension.
/// numba raises its `TypingError` when the reference calls `run_thermal` with it; the text
/// of numba names files of its installation and is not reproduced.
fn heat_plan_typing_error(heat_w: &NdArray<f64>) -> Error {
    Error::Typing(format!(
        "thermal_heat_w has {} dimensions: its rows are not one-dimensional heat plans, which \
         the compiled reference is written for",
        heat_w.shape().len()
    ))
}

/// Returns the error of a Python tuple that has no entry at an index.
fn tuple_index_error() -> Error {
    Error::Index("tuple index out of range".to_owned())
}

/// Returns the error of numpy for an array that does not fit the place it is assigned to.
fn broadcast_error(from: usize, into: usize) -> Error {
    Error::Value(format!(
        "could not broadcast input array from shape ({from},) into shape ({into},)"
    ))
}

/// Simulates the thermal devices of a plan from `start_slot` on.
///
/// Port of `simulate.py:simulate_thermal`.
///
/// `start` is the state at `start_slot`; the Python default `None` is the state of the
/// problem at slot 0. The plan is not validated here ([`simulate`] does that before), so
/// its heat plan can have another shape than the problem: of a heat row that is shorter
/// than the horizon only its slots are simulated, and a row of one value (also the one
/// value a one-dimensional plan has per device) then counts for every slot of the result's
/// `heat_w`, as numpy repeats it.
///
/// # Errors
///
/// - `ValueError` if a heat power lies outside the operating table of its slot, if a later
///   start has no start state, if the start is behind the horizon, and for a heat row that
///   is shorter than the horizon and not one value from the start slot on (numpy's "could
///   not broadcast input array from shape (0,) into shape (2,)"). A start behind the
///   horizon gives the results a negative number of slots, which numpy refuses: "negative
///   dimensions are not allowed", and "Maximum allowed dimension exceeded" for a start more
///   than 2^63 slots behind it (numpy checks first that a dimension fits 64 bits).
/// - `IndexError` if the heat plan has no row for a device (numpy's "index 1 is out of
///   bounds for axis 0 with size 1") or the start state no entry (Python's "tuple index
///   out of range").
/// - A heat row longer than the horizon, and a start state with more temperatures than the
///   device has states, make the compiled functions read and write outside their arrays,
///   see [`eos_models::thermal::run_thermal`].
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
    // length = slots - start_slot, a Python int: negative for a start behind the horizon.
    let signed_length = slots as i128 - start_slot as i128;
    let mut temperatures = Vec::with_capacity(devices);
    // np.zeros((devices, length)): numpy refuses a negative length here.
    let results = [devices as i128, signed_length];
    let mut heat = NdArray::try_filled_signed(&results, 0.0)?;
    let mut electric = NdArray::try_filled_signed(&results, 0.0)?;
    let mut share = NdArray::try_filled_signed(&results, 0.0)?;
    let length = heat.shape()[1];
    let mut under_kh = vec![0.0; devices];
    let mut over_kh = vec![0.0; devices];
    let mut protection_kh = vec![0.0; devices];
    for (device, unit) in problem.thermal.iter().enumerate() {
        let mut trajectory = NdArray::try_filled(&[length + 1, unit.states()], 0.0)?;
        let heat_row = heat_row(&plan.thermal_heat_w, device)?;
        let temperature0 = start
            .temperature_c
            .get(device)
            .ok_or_else(tuple_index_error)?;
        let previous_share = *start.share.get(device).ok_or_else(tuple_index_error)?;
        // The arguments of run_thermal are complete: now numba looks at their types.
        let Some(heat_row) = heat_row else {
            return Err(heat_plan_typing_error(&plan.thermal_heat_w));
        };
        let row = device * length..(device + 1) * length;
        // The rows of this device: the compiled function writes one value per slot of the
        // heat row from the start slot on. More slots than the horizon has do not get that
        // far: the outdoor temperature of the first of them is read before, outside its
        // array.
        let status = thm::run_thermal(
            &unit.arrays(),
            start_slot,
            temperature0,
            previous_share,
            &heat_row,
            &mut trajectory,
            &mut electric.as_mut_slice()[row.clone()],
            &mut share.as_mut_slice()[row.clone()],
        )?;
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
            unit.comfort_min_c(),
            unit.comfort_max_c(),
            unit.protection_min_c(),
            unit.slot_hours(),
            unit.under_weight(),
            &mut measures,
        )?;
        [under_kh[device], over_kh[device], protection_kh[device]] = measures;
        temperatures.push(trajectory);
        // heat[device] = heat_row[start_slot:]
        let planned = heat_row.get(start_slot..).unwrap_or(&[]);
        let target = &mut heat.as_mut_slice()[row];
        if planned.len() == length {
            target.copy_from_slice(planned);
        } else if let [value] = *planned {
            target.fill(value);
        } else {
            return Err(broadcast_error(planned.len(), length));
        }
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
/// Port of `simulate.py:thermal_load_wh`.
///
/// # Errors
///
/// `ValueError` of numpy if the result does not cover the slots from its start slot to
/// the end of the horizon of this problem ("could not broadcast input array from shape
/// (3,) into shape (2,)"). A result of one slot is not an error: numpy repeats its value
/// for every slot from the start slot on.
pub fn thermal_load_wh(
    problem: &PlanningProblem,
    result: &ThermalResult,
) -> Result<Vec<f64>, Error> {
    let mut load = vec![0.0; problem.slots()];
    let electric = np::sum_axis0(&result.electric_wh);
    // load[start_slot:] = electric
    let target = load.get_mut(result.start_slot..).unwrap_or(&mut []);
    if electric.len() == target.len() {
        target.copy_from_slice(&electric);
    } else if let [value] = *electric {
        target.fill(value);
    } else {
        return Err(broadcast_error(electric.len(), target.len()));
    }
    Ok(load)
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
fn load_with_thermal(
    problem: &PlanningProblem,
    thermal: &ThermalResult,
) -> Result<Vec<f64>, Error> {
    Ok(problem
        .load_wh
        .iter()
        .zip(thermal_load_wh(problem, thermal)?)
        .map(|(&base, heat)| base + heat)
        .collect())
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
/// Port of `simulate.py:simulate`.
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
/// The slots and indices of this module are unsigned. The reference refuses a negative
/// `start_slot` like one behind the horizon: on a problem of one slot,
/// `simulate(start_slot=-1)` raises `ValueError("start_slot -1 is outside of 0 ... 1.")`
/// before it looks at the state of charge (`simulate.py:313`). No caller in
/// `src/akkudoktoreos` passes one, and the port has no form for it.
///
/// # Errors
///
/// - `ValueError` with the message of the reference: a start slot behind the horizon, a
///   later start without its state, a state of charge or a plan of another shape than the
///   problem gives, a heat outside the operating table.
/// - What [`simulate_thermal`] and [`thermal_load_wh`] return for the start state of the
///   thermal devices, which is not validated: `IndexError` for a state without the entry
///   of a device, [`Error::Undefined`] for one with more temperatures than the device has
///   states.
/// - What [`core::run_plan`] returns: `ZeroDivisionError` where the kernel divides by
///   zero, [`Error::Undefined`] where a NaN or a parameter outside its range makes the
///   compiled code read outside its tables.
/// - What [`PlanningProblem::kernel_arrays`] returns.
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
    let mut series = NdArray::try_filled(&[core::N_SERIES, length], 0.0)?;
    let mut device = NdArray::try_filled(&[storages, core::N_DEVICE, length], 0.0)?;
    let mut totals = [0.0; core::N_TOTALS];
    let plan_arrays = plan_arrays(problem, plan)?;
    let mut thermal = None;
    let mut load = None;
    if !problem.thermal.is_empty() {
        let result = simulate_thermal(problem, plan, start_slot, initial_thermal)?;
        load = Some(load_with_thermal(problem, &result)?);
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
    let mut battery_power_w = NdArray::try_filled(&[batteries, length], 0.0)?;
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
/// Port of `simulate.py:shared_thermal_load`.
///
/// The load is the base load without thermal devices and, with them, the base load plus
/// their electricity. `None` if the plans differ in their heat plans (each then needs its
/// own load).
///
/// The result is a copy. Without thermal devices or without plans the reference returns
/// the load array of the problem itself; its callers only read it.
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
    Ok(Some(load_with_thermal(problem, &result)?))
}

/// Simulates many plans from slot 0 and returns their totals.
///
/// Port of `simulate.py:simulate_batch`.
///
/// The totals equal those of [`simulate`] for each plan.
///
/// # Errors
///
/// What [`simulate`] returns for a plan. `ValueError` of numpy ("array is too big; ...")
/// if the appliance starts of the batch, `(plans, appliances, cycles)`, have more bytes
/// than `i64::MAX`: only plans of a problem without appliances can have starts that wide.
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
    let width = cycles.max(1);
    // The width is that of the widest starts of a plan, which without an appliance is a
    // number no memory holds: numpy refuses what does not fit an array.
    let mut starts = NdArray::try_filled(&[count, problem.appliances.len(), width], -1_i64)?;
    for (position, plan) in arrays.iter().enumerate() {
        for appliance in 0..problem.appliances.len() {
            for (cycle, &start) in plan.plan_starts.row(appliance).iter().enumerate() {
                starts[[position, appliance, cycle]] = start;
            }
        }
    }
    let mut totals = NdArray::try_filled(&[count, core::N_TOTALS], 0.0)?;
    let arguments = kernel_arguments(problem, Some(&load))?;
    let soc_start = initial_state(problem)?;
    let batch = BatchPlanArrays {
        plans_grid_charge: &stack(
            arrays.iter().map(|plan| plan.plan_grid_charge).collect(),
            batteries,
        )?,
        plans_discharge_limit: &stack(
            arrays
                .iter()
                .map(|plan| plan.plan_discharge_limit)
                .collect(),
            batteries,
        )?,
        plans_pv_charge: &stack(
            arrays.iter().map(|plan| plan.plan_pv_charge).collect(),
            batteries,
        )?,
        plans_export: &stack(
            arrays.iter().map(|plan| plan.plan_export).collect(),
            batteries,
        )?,
        plans_vehicle_charge: &stack(
            arrays.iter().map(|plan| plan.plan_vehicle_charge).collect(),
            vehicles,
        )?,
        plans_starts: &starts,
    };
    core::run_batch(&soc_start, &arguments, &batch, &mut totals)?;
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
