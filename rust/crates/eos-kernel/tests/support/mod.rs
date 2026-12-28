//! Readers of recorded problems, plans and results, shared by the golden tests of this
//! crate.
//!
//! The kernel cases name their problem (`"many"`, `"rough"`, ...) and do not repeat it:
//! the problems are the results of the case `kernel/problem/scenario`, recorded from
//! `parity/targets/kernelscenarios.py`. [`Scenarios`] builds them from there.

#![allow(
    dead_code,
    reason = "each test binary uses another part of this module"
)]

#[path = "../../../eos-models/tests/common/mod.rs"]
pub mod common;

use std::collections::BTreeMap;

use eos_kernel::core::{KernelInputs, PlanArrays};
use eos_kernel::problem::KernelArrays;
use eos_kernel::simulate::{BatchResult, SimulationResult, ThermalResult, ThermalStart};
use eos_kernel::{GridConnection, Plan, PlanningProblem, PlanningProblemArgs};
use eos_numeric::{NdArray, View2};
use eos_parity::{Call, Case, Error, Report, Value};

use common::{appliance_params, inverter_params, number, storages, thermal_params};

/// Replays every call of a case with a function that gives the comparison of one call.
pub fn replay(
    name: &str,
    mut compare: impl FnMut(&Call, &mut Report) -> Result<(), Error>,
) -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load(name)?;
    assert!(!case.calls.is_empty(), "{name} has no calls");
    for call in &case.calls {
        common::owned_values(call);
        compare(call, &mut report)?;
    }
    report.finish();
    Ok(())
}

/// Returns a count or an index as the recorded Python int.
pub fn int(value: usize) -> Value {
    Value::from(i64::try_from(value).expect("a small number"))
}

/// Returns a recorded series: an array of floats, a list or tuple of numbers, or one
/// number, which `np.ascontiguousarray` in the reference makes a series of one value.
pub fn series(value: &Value) -> Result<Vec<f64>, Error> {
    match value {
        Value::List(items) => items.iter().map(number).collect(),
        Value::Float(_) | Value::Int(_) => Ok(vec![number(value)?]),
        other => other.to_f64s(),
    }
}

/// Returns a recorded tuple of counts.
fn counts(value: &Value) -> Result<Vec<usize>, Error> {
    value.as_list()?.iter().map(Value::as_usize).collect()
}

/// Returns a recorded `GridConnection`.
fn grid(value: &Value) -> Result<GridConnection, Error> {
    let limit = |name: &str| match value.get(name)? {
        Value::Null => Ok(None),
        other => number(other).map(Some),
    };
    Ok(GridConnection {
        import_limit_w: limit("import_limit_w")?,
        export_limit_w: limit("export_limit_w")?,
    })
}

/// Sets one argument of a problem from its recorded value.
///
/// # Panics
///
/// If `PlanningProblem` has no argument of that name.
fn set_argument(args: &mut PlanningProblemArgs, name: &str, value: &Value) -> Result<(), Error> {
    match name {
        "slot_duration_h" => args.slot_duration_h = number(value)?,
        "pv_wh" => args.pv_wh = series(value)?,
        "load_wh" => args.load_wh = series(value)?,
        "import_price_per_wh" => args.import_price_per_wh = series(value)?,
        "feed_in_tariff_per_wh" => args.feed_in_tariff_per_wh = series(value)?,
        "batteries" => args.batteries = storages(value)?,
        "vehicles" => args.vehicles = storages(value)?,
        "inverters" => {
            args.inverters = value
                .as_list()?
                .iter()
                .map(inverter_params)
                .collect::<Result<_, _>>()?;
        }
        "appliances" => {
            args.appliances = value
                .as_list()?
                .iter()
                .map(appliance_params)
                .collect::<Result<_, _>>()?;
        }
        "appliance_cycles" => args.appliance_cycles = counts(value)?,
        "thermal" => {
            args.thermal = value
                .as_list()?
                .iter()
                .map(thermal_params)
                .collect::<Result<_, _>>()?;
        }
        "grid" => args.grid = grid(value)?,
        "first_slot_fraction" => args.first_slot_fraction = number(value)?,
        "direct_marketing" => args.direct_marketing = value.as_bool()?,
        "tail_pv_wh" => args.tail_pv_wh = series(value)?,
        "tail_load_wh" => args.tail_load_wh = series(value)?,
        "tail_import_price_per_wh" => args.tail_import_price_per_wh = series(value)?,
        "tail_feed_in_tariff_per_wh" => args.tail_feed_in_tariff_per_wh = series(value)?,
        "load_margin_wh" => args.load_margin_wh = series(value)?,
        other => panic!("PlanningProblem has no argument {other:?}"),
    }
    Ok(())
}

/// Replaces the arguments a recorded dict names.
pub fn change_arguments(args: &mut PlanningProblemArgs, changes: &Value) -> Result<(), Error> {
    for (name, value) in changes.as_map()? {
        set_argument(args, name, value)?;
    }
    Ok(())
}

/// Returns the constructor arguments of a recorded `PlanningProblem`: all its fields.
pub fn problem_args(value: &Value) -> Result<PlanningProblemArgs, Error> {
    let mut args = PlanningProblemArgs::new(0.0, Vec::new(), Vec::new(), Vec::new(), Vec::new());
    let fields = value.as_map()?;
    assert_eq!(fields.len(), 19, "PlanningProblem has 19 fields");
    change_arguments(&mut args, value)?;
    Ok(args)
}

/// The problems of `parity/targets/kernelscenarios.py` by name.
pub struct Scenarios {
    recorded: BTreeMap<String, Value>,
    built: BTreeMap<String, PlanningProblem>,
}

impl Scenarios {
    /// Loads the case `kernel/problem/scenario`.
    pub fn load() -> Result<Self, Error> {
        let mut recorded = BTreeMap::new();
        // Inspected, not loaded: `scenarios_are_built_like_recorded` replays the case.
        for call in &Case::inspect("kernel/problem/scenario")?.calls {
            let result = call.result().expect("a scenario is built").clone();
            recorded.insert(call.arg("name")?.as_str()?.to_owned(), result);
        }
        Ok(Self {
            recorded,
            built: BTreeMap::new(),
        })
    }

    /// Returns the names of all problems.
    pub fn names(&self) -> Vec<String> {
        self.recorded.keys().cloned().collect()
    }

    /// Returns the constructor arguments of the problem with the given name.
    ///
    /// # Panics
    ///
    /// If there is no problem of that name.
    pub fn args(&self, name: &str) -> Result<PlanningProblemArgs, Error> {
        let recorded = self
            .recorded
            .get(name)
            .unwrap_or_else(|| panic!("no scenario {name:?}"));
        problem_args(recorded)
    }

    /// Returns the problem with the given name (built once, so its kernel arrays too).
    ///
    /// # Panics
    ///
    /// If there is no problem of that name or it is not valid: Python built it.
    pub fn problem(&mut self, name: &str) -> Result<&PlanningProblem, Error> {
        if !self.built.contains_key(name) {
            let problem = PlanningProblem::new(self.args(name)?).expect("a recorded problem");
            self.built.insert(name.to_owned(), problem);
        }
        Ok(&self.built[name])
    }

    /// Returns the problem a call names in its argument `scenario`.
    pub fn of(&mut self, call: &Call) -> Result<&PlanningProblem, Error> {
        self.problem(call.arg("scenario")?.as_str()?)
    }
}

/// Returns a recorded plan: the dict of the arrays of `Plan` by name. Without
/// `thermal_heat_w` the plan has the default of the dataclass.
pub fn plan(value: &Value) -> Result<Plan, Error> {
    let array = |name: &str| value.get(name)?.to_ndarray_f64();
    let mut plan = Plan::new(
        array("battery_grid_charge")?,
        array("battery_discharge_limit")?,
        array("battery_pv_charge")?,
        array("battery_export")?,
        array("vehicle_charge")?,
        value.get("appliance_starts")?.to_ndarray_i64()?,
    );
    if let Some(heat) = value.as_map()?.get("thermal_heat_w") {
        plan.thermal_heat_w = heat.to_ndarray_f64()?;
    }
    Ok(plan)
}

/// Replaces the arrays of a plan a recorded dict names.
pub fn change_plan(plan: &mut Plan, changes: &Value) -> Result<(), Error> {
    for (name, value) in changes.as_map()? {
        match name.as_str() {
            "battery_grid_charge" => plan.battery_grid_charge = value.to_ndarray_f64()?,
            "battery_discharge_limit" => plan.battery_discharge_limit = value.to_ndarray_f64()?,
            "battery_pv_charge" => plan.battery_pv_charge = value.to_ndarray_f64()?,
            "battery_export" => plan.battery_export = value.to_ndarray_f64()?,
            "vehicle_charge" => plan.vehicle_charge = value.to_ndarray_f64()?,
            "appliance_starts" => plan.appliance_starts = value.to_ndarray_i64()?,
            "thermal_heat_w" => plan.thermal_heat_w = value.to_ndarray_f64()?,
            other => panic!("Plan has no array {other:?}"),
        }
    }
    Ok(())
}

/// Returns a plan as the recorded dict of its arrays.
pub fn plan_value(plan: &Plan) -> Value {
    Value::map([
        (
            "battery_grid_charge",
            Value::from(&plan.battery_grid_charge),
        ),
        (
            "battery_discharge_limit",
            Value::from(&plan.battery_discharge_limit),
        ),
        ("battery_pv_charge", Value::from(&plan.battery_pv_charge)),
        ("battery_export", Value::from(&plan.battery_export)),
        ("vehicle_charge", Value::from(&plan.vehicle_charge)),
        ("appliance_starts", Value::from(&plan.appliance_starts)),
        ("thermal_heat_w", Value::from(&plan.thermal_heat_w)),
    ])
}

/// Returns a view as the array it shows.
pub fn view_value(view: View2<'_, f64>) -> Value {
    let mut values = Vec::with_capacity(view.rows() * view.columns());
    for row in 0..view.rows() {
        values.extend_from_slice(view.row(row));
    }
    common::shaped(&[view.rows(), view.columns()], &values)
}

/// Returns the arrays of a plan as the recorded tuple of `_plan_arrays`.
pub fn plan_arrays_value(arrays: &PlanArrays<'_>) -> Value {
    let starts = arrays.plan_starts;
    let mut values = Vec::with_capacity(starts.rows() * starts.columns());
    for row in 0..starts.rows() {
        values.extend_from_slice(starts.row(row));
    }
    let starts = NdArray::from_vec(&[starts.rows(), starts.columns()], values)
        .expect("rows times columns values");
    Value::list([
        view_value(arrays.plan_grid_charge),
        view_value(arrays.plan_discharge_limit),
        view_value(arrays.plan_pv_charge),
        view_value(arrays.plan_export),
        view_value(arrays.plan_vehicle_charge),
        Value::from(&starts),
    ])
}

/// Returns the kernel arrays as the recorded dict, without the load table.
pub fn kernel_arrays_value(data: &KernelArrays) -> Value {
    Value::map([
        ("constants", Value::from(data.constants.as_slice())),
        ("storage_fields", Value::from(&data.storage_fields)),
        ("storage_tables", Value::from(&data.storage_tables)),
        ("storage_rates", Value::from(&data.storage_rates)),
        ("storage_available", Value::from(&data.storage_available)),
        ("storage_floor", Value::from(&data.storage_floor)),
        ("inverter_fields", Value::from(&data.inverter_fields)),
        ("curve_x", Value::from(&data.curve_x)),
        ("curve_y", Value::from(&data.curve_y)),
        ("run_energy", Value::from(&data.run_energy)),
        ("run_slots", Value::from(&data.run_slots)),
        ("pinned", Value::from(&data.pinned)),
        (
            "initial_soc_wh",
            Value::from(data.initial_soc_wh.as_slice()),
        ),
    ])
}

/// Returns what is given to the kernel as the recorded tuple of `_kernel_arguments`,
/// without the three arrays of the load table.
pub fn kernel_inputs_value(inputs: &KernelInputs<'_>) -> Value {
    Value::list([
        Value::from(inputs.constants),
        Value::from(inputs.pv),
        Value::from(inputs.load),
        Value::from(inputs.price),
        Value::from(inputs.tariff),
        Value::from(inputs.s_fields),
        Value::from(inputs.s_tables),
        Value::from(inputs.s_rates),
        Value::from(inputs.s_available),
        Value::from(inputs.s_floor),
        int(inputs.batteries),
        Value::from(inputs.i_fields),
        Value::from(inputs.curve_x),
        Value::from(inputs.curve_y),
        Value::from(inputs.run_energy),
        Value::from(inputs.run_slots),
        Value::from(inputs.pinned),
    ])
}

/// Returns a recorded `ThermalStart`.
pub fn thermal_start(value: &Value) -> Result<ThermalStart, Error> {
    Ok(ThermalStart {
        temperature_c: value
            .get("temperature_c")?
            .as_list()?
            .iter()
            .map(Value::to_f64s)
            .collect::<Result<_, _>>()?,
        share: value
            .get("share")?
            .as_list()?
            .iter()
            .map(number)
            .collect::<Result<_, _>>()?,
    })
}

/// Returns the recorded `ThermalStart` of an argument that is `None` by default.
pub fn optional_thermal_start(value: &Value) -> Result<Option<ThermalStart>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        thermal_start(value).map(Some)
    }
}

/// Returns a thermal state as the recorded dataclass.
pub fn thermal_start_value(start: &ThermalStart) -> Value {
    Value::map([
        (
            "temperature_c",
            Value::list(
                start
                    .temperature_c
                    .iter()
                    .map(|temperatures| Value::from(temperatures.as_slice())),
            ),
        ),
        ("share", Value::list(start.share.iter().copied())),
    ])
}

/// Returns the thermal trajectories as the recorded dataclass.
pub fn thermal_result_value(result: &ThermalResult) -> Value {
    Value::map([
        ("start_slot", int(result.start_slot())),
        (
            "temperature_c",
            Value::list(result.temperature_c().iter().map(Value::from)),
        ),
        ("heat_w", Value::from(result.heat_w())),
        ("electric_wh", Value::from(result.electric_wh())),
        ("share", Value::from(result.share())),
        ("under_kh", Value::from(result.under_kh())),
        ("over_kh", Value::from(result.over_kh())),
        ("protection_kh", Value::from(result.protection_kh())),
        (
            "initial_share",
            Value::list(result.initial_share().iter().copied()),
        ),
    ])
}

/// Returns a simulation result as the recorded dataclass.
pub fn simulation_value(result: &SimulationResult) -> Value {
    let floats = |values: &Vec<f64>| Value::from(values.as_slice());
    Value::map([
        ("start_slot", int(result.start_slot)),
        ("load_wh", floats(&result.load_wh)),
        ("grid_import_wh", floats(&result.grid_import_wh)),
        ("grid_export_wh", floats(&result.grid_export_wh)),
        ("cost_eur", floats(&result.cost_eur)),
        ("revenue_eur", floats(&result.revenue_eur)),
        ("losses_wh", floats(&result.losses_wh)),
        ("appliance_wh", floats(&result.appliance_wh)),
        ("import_price_per_wh", floats(&result.import_price_per_wh)),
        (
            "feed_in_tariff_per_wh",
            floats(&result.feed_in_tariff_per_wh),
        ),
        ("import_excess_wh", floats(&result.import_excess_wh)),
        ("export_curtailed_wh", floats(&result.export_curtailed_wh)),
        (
            "energy_balance_residual_wh",
            floats(&result.energy_balance_residual_wh),
        ),
        ("vehicle_loss_wh", floats(&result.vehicle_loss_wh)),
        ("soc_pct", Value::from(&result.soc_pct)),
        ("vehicle_soc_pct", Value::from(&result.vehicle_soc_pct)),
        ("soc_wh", Value::from(&result.soc_wh)),
        ("battery_power_w", Value::from(&result.battery_power_w)),
        (
            "battery_discharge_ac_wh",
            Value::from(&result.battery_discharge_ac_wh),
        ),
        (
            "battery_pv_charge_wh",
            Value::from(&result.battery_pv_charge_wh),
        ),
        (
            "battery_grid_charge_ac_wh",
            Value::from(&result.battery_grid_charge_ac_wh),
        ),
        ("vehicle_power_w", Value::from(&result.vehicle_power_w)),
        ("charge_raw_wh", Value::from(&result.charge_raw_wh)),
        ("charge_stored_wh", Value::from(&result.charge_stored_wh)),
        ("discharge_raw_wh", Value::from(&result.discharge_raw_wh)),
        ("discharge_dc_wh", Value::from(&result.discharge_dc_wh)),
        ("final_soc_wh", floats(&result.final_soc_wh)),
        ("total_cost_eur", Value::from(result.total_cost_eur)),
        ("total_revenue_eur", Value::from(result.total_revenue_eur)),
        ("total_balance_eur", Value::from(result.total_balance_eur)),
        ("total_losses_wh", Value::from(result.total_losses_wh)),
        (
            "total_import_excess_wh",
            Value::from(result.total_import_excess_wh),
        ),
        (
            "total_export_curtailed_wh",
            Value::from(result.total_export_curtailed_wh),
        ),
        (
            "thermal",
            result
                .thermal
                .as_ref()
                .map_or(Value::Null, thermal_result_value),
        ),
    ])
}

/// Returns the totals of a batch as the recorded dataclass.
pub fn batch_value(result: &BatchResult) -> Value {
    let floats = |values: &Vec<f64>| Value::from(values.as_slice());
    Value::map([
        ("total_cost_eur", floats(&result.total_cost_eur)),
        ("total_revenue_eur", floats(&result.total_revenue_eur)),
        ("total_balance_eur", floats(&result.total_balance_eur)),
        ("total_losses_wh", floats(&result.total_losses_wh)),
        (
            "total_import_excess_wh",
            floats(&result.total_import_excess_wh),
        ),
        (
            "total_export_curtailed_wh",
            floats(&result.total_export_curtailed_wh),
        ),
    ])
}
