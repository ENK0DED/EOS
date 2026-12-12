//! Replays the golden cases of `akkudoktoreos.optimization.kernel.simulate`.

mod support;

use std::collections::BTreeMap;

use eos_kernel::simulate::{self, SimulationResult, ThermalResult, ThermalResultArgs};
use eos_kernel::{Plan, PlanningProblem};
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Value};
use support::common::{compare_outcome, layouts_as_recorded, number, shaped, two_to};
use support::{
    Scenarios, batch_value, change_plan, kernel_inputs_value, optional_thermal_start,
    plan_arrays_value, replay, simulation_value, thermal_result_value, thermal_start_value,
};

/// Returns one entry of the first dimension of an array: `array[index]`.
fn entry<T: Copy>(array: &NdArray<T>, index: usize) -> NdArray<T> {
    let shape = &array.shape()[1..];
    let size: usize = shape.iter().product();
    let values = array.as_slice()[index * size..(index + 1) * size].to_vec();
    NdArray::from_vec(shape, values).expect("the values of the shape")
}

/// The random plans of the case `kernel/simulate/plans` by the name of their problem.
struct Plans(BTreeMap<String, Vec<Plan>>);

impl Plans {
    /// Loads the case and splits its arrays into plans.
    fn load() -> Result<Self, Error> {
        let mut plans = BTreeMap::new();
        // Inspected, not replayed: the plans are random inputs of the other cases, drawn by
        // the recorder, and the port has no function that makes them.
        for call in &Case::inspect("kernel/simulate/plans")?.calls {
            let stacked = call.result().expect("the plans are recorded");
            let floats = |name: &str| stacked.get(name)?.to_ndarray_f64();
            let grid_charge = floats("battery_grid_charge")?;
            let discharge_limit = floats("battery_discharge_limit")?;
            let pv_charge = floats("battery_pv_charge")?;
            let export = floats("battery_export")?;
            let vehicle_charge = floats("vehicle_charge")?;
            let starts = stacked.get("appliance_starts")?.to_ndarray_i64()?;
            let heat = floats("thermal_heat_w")?;
            let count = grid_charge.shape()[0];
            let of_problem = (0..count)
                .map(|position| {
                    let mut plan = Plan::new(
                        entry(&grid_charge, position),
                        entry(&discharge_limit, position),
                        entry(&pv_charge, position),
                        entry(&export, position),
                        entry(&vehicle_charge, position),
                        entry(&starts, position),
                    );
                    plan.thermal_heat_w = entry(&heat, position);
                    plan
                })
                .collect();
            plans.insert(call.arg("scenario")?.as_str()?.to_owned(), of_problem);
        }
        Ok(Self(plans))
    }

    /// Returns the plans of a problem.
    fn of(&self, scenario: &str) -> &[Plan] {
        &self.0[scenario]
    }

    /// Returns the plan a call chooses: `None` for the idle plan, a position in the plans
    /// of the problem, or the arrays that replace those of the idle plan.
    fn choose(
        &self,
        scenario: &str,
        problem: &PlanningProblem,
        choice: &Value,
    ) -> Result<Plan, Error> {
        match choice {
            Value::Int(_) => Ok(self.of(scenario)[choice.as_usize()?].clone()),
            Value::Null => Ok(Plan::idle(problem).expect("the arrays of a small problem")),
            changes => {
                let mut plan = Plan::idle(problem).expect("the arrays of a small problem");
                change_plan(&mut plan, changes)?;
                Ok(plan)
            }
        }
    }

    /// Returns the plans of a batch call: its arguments `plans` and `shared_heat`.
    fn batch(
        &self,
        scenario: &str,
        problem: &PlanningProblem,
        call: &Call,
    ) -> Result<Vec<Plan>, Error> {
        let mut chosen = match call.arg("plans")? {
            Value::Null => self.of(scenario).to_vec(),
            choices => choices
                .as_list()?
                .iter()
                .map(|choice| self.choose(scenario, problem, choice))
                .collect::<Result<_, _>>()?,
        };
        if call.arg("shared_heat")?.as_bool()? {
            let first = chosen[0].thermal_heat_w.clone();
            for plan in &mut chosen[1..] {
                plan.thermal_heat_w = first.clone();
            }
        }
        Ok(chosen)
    }
}

/// Returns the name of the problem of a call.
fn scenario_of(call: &Call) -> Result<&str, Error> {
    call.arg("scenario")?.as_str()
}

/// Returns the optional one-dimensional float array argument of a call.
fn optional_floats(call: &Call, name: &str) -> Result<Option<Vec<f64>>, Error> {
    let value = call.arg(name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value.to_f64s().map(Some)
    }
}

/// Returns the optional float array argument of a call.
fn optional_array(call: &Call, name: &str) -> Result<Option<NdArray<f64>>, Error> {
    let value = call.arg(name)?;
    if value.is_null() {
        Ok(None)
    } else {
        value.to_ndarray_f64().map(Some)
    }
}

/// Returns the floats of a recorded tuple of floats.
fn tuple(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.as_list()?.iter().map(number).collect()
}

#[test]
fn simulate_whole_results() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/simulate", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let plan = plans.choose(scenario, problem, call.arg("plan")?)?;
        let initial_soc_wh = optional_floats(call, "initial_soc_wh")?;
        let initial_thermal = optional_thermal_start(call.arg("initial_thermal")?)?;
        let slot_soc_wh = optional_array(call, "slot_soc_wh")?;
        let actual = simulate::simulate(
            problem,
            &plan,
            call.arg("start_slot")?.as_usize()?,
            initial_soc_wh.as_deref(),
            initial_thermal.as_ref(),
            slot_soc_wh.as_ref(),
        );
        // The rows per device are views of one array in the reference.
        let actual = actual.map(|result| {
            let value = simulation_value(&result);
            match call.result() {
                Some(recorded) => layouts_as_recorded(value, recorded),
                None => value,
            }
        });
        report.add(compare_outcome(call, actual));
        Ok(())
    })
}

/// Returns the row of the case `simulate_each` for a result: totals, final states of
/// charge, and per thermal device its measures and last temperatures.
fn digest(result: &SimulationResult) -> Vec<f64> {
    let mut row = vec![
        result.total_cost_eur,
        result.total_revenue_eur,
        result.total_balance_eur,
        result.total_losses_wh,
        result.total_import_excess_wh,
        result.total_export_curtailed_wh,
    ];
    row.extend_from_slice(&result.final_soc_wh);
    if let Some(thermal) = &result.thermal {
        for (device, trajectory) in thermal.temperature_c().iter().enumerate() {
            row.extend([
                thermal.under_kh()[device],
                thermal.over_kh()[device],
                thermal.protection_kh()[device],
            ]);
            let states = trajectory.shape()[1];
            let values = trajectory.as_slice();
            row.extend_from_slice(&values[values.len() - states..]);
        }
    }
    row
}

#[test]
fn simulate_each_plan() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/simulate_each", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let mut rows = Vec::new();
        let mut width = 0;
        for plan in plans.of(scenario) {
            let result = simulate::simulate(problem, plan, 0, None, None, None)
                .expect("a plan of a valid problem");
            let row = digest(&result);
            width = row.len();
            rows.extend(row);
        }
        report.add(call.compare_result(shaped(&[plans.of(scenario).len(), width], &rows)));
        Ok(())
    })
}

#[test]
fn simulate_batch() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/simulate_batch", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let batch = plans.batch(scenario, problem, call)?;
        let actual = simulate::simulate_batch(problem, &batch);
        report.add(compare_outcome(
            call,
            actual.map(|result| batch_value(&result)),
        ));
        Ok(())
    })
}

/// Idle plans whose appliance starts have no row and 2**power columns: the stack of a
/// batch is refused by its bytes, although it has no element.
#[test]
fn simulate_batch_starts() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/simulate_batch_starts", |call, report| {
        let problem = scenarios.of(call)?;
        let columns = two_to(call.arg("power")?, 0)?;
        let mut plan = Plan::idle(problem).expect("the arrays of a small problem");
        plan.appliance_starts =
            NdArray::from_vec(&[0, columns], Vec::new()).expect("an array of numpy");
        let batch = vec![plan; call.arg("count")?.as_usize()?];
        let actual = simulate::simulate_batch(problem, &batch);
        report.add(compare_outcome(
            call,
            actual.map(|result| batch_value(&result)),
        ));
        Ok(())
    })
}

#[test]
fn shared_thermal_load() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/shared_thermal_load", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let batch = plans.batch(scenario, problem, call)?;
        let actual = simulate::shared_thermal_load(problem, &batch);
        report.add(compare_outcome(
            call,
            actual.map(|load| load.map_or(Value::Null, Value::from)),
        ));
        Ok(())
    })
}

#[test]
fn initial_state() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/initial_state", |call, report| {
        let problem = scenarios.of(call)?;
        report.add(compare_outcome(call, simulate::initial_state(problem)));
        Ok(())
    })
}

#[test]
fn initial_thermal_state() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/initial_thermal_state", |call, report| {
        let problem = scenarios.of(call)?;
        let actual = simulate::initial_thermal_state(problem);
        report.add(call.compare_result(thermal_start_value(&actual)));
        Ok(())
    })
}

#[test]
fn plan_arrays() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/plan_arrays", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let plan = plans.choose(scenario, problem, call.arg("plan")?)?;
        let actual = simulate::plan_arrays(problem, &plan);
        report.add(compare_outcome(
            call,
            actual.map(|arrays| plan_arrays_value(&arrays)),
        ));
        Ok(())
    })
}

#[test]
fn kernel_arguments() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/kernel_arguments", |call, report| {
        let problem = scenarios.of(call)?;
        let load = optional_floats(call, "load")?;
        let actual = simulate::kernel_arguments(problem, load.as_deref());
        report.add(compare_outcome(
            call,
            actual.map(|inputs| kernel_inputs_value(&inputs)),
        ));
        Ok(())
    })
}

#[test]
fn simulate_thermal() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    let plans = Plans::load()?;
    replay("kernel/simulate/simulate_thermal", |call, report| {
        let scenario = scenario_of(call)?;
        let problem = scenarios.problem(scenario)?;
        let plan = match call.arg("heat_w")? {
            position @ Value::Int(_) => plans.of(scenario)[position.as_usize()?].clone(),
            heat => {
                let mut plan = Plan::idle(problem).expect("the arrays of a small problem");
                plan.thermal_heat_w = heat.to_ndarray_f64()?;
                plan
            }
        };
        let start = optional_thermal_start(call.arg("start")?)?;
        let actual = simulate::simulate_thermal(
            problem,
            &plan,
            call.arg("start_slot")?.as_usize()?,
            start.as_ref(),
        );
        report.add(compare_outcome(
            call,
            actual.map(|result| thermal_result_value(&result)),
        ));
        Ok(())
    })
}

#[test]
fn simulate_thermal_from() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/simulate_thermal_from", |call, report| {
        let problem = scenarios.of(call)?;
        let plan = Plan::idle(problem).expect("the arrays of a small problem");
        let start = optional_thermal_start(call.arg("start")?)?;
        let start_slot = two_to(call.arg("power")?, call.arg("more")?.as_i64()?)?;
        let actual = simulate::simulate_thermal(problem, &plan, start_slot, start.as_ref());
        report.add(compare_outcome(
            call,
            actual.map(|result| thermal_result_value(&result)),
        ));
        Ok(())
    })
}

/// Returns a thermal result of the given run shares, like `_thermal_result` of the
/// recording target. What is not given is zero: the functions under test do not read it,
/// and a `ThermalResult` only exists with fields that belong together.
fn thermal_result(
    start_slot: usize,
    share: NdArray<f64>,
    temperature_c: Option<Vec<NdArray<f64>>>,
    electric_wh: Option<NdArray<f64>>,
    initial_share: Option<Vec<f64>>,
) -> ThermalResult {
    let (devices, length) = (share.shape()[0], share.shape()[1]);
    ThermalResult::new(ThermalResultArgs {
        start_slot,
        temperature_c: temperature_c
            .unwrap_or_else(|| vec![NdArray::filled(&[length + 1, 0], 0.0); devices]),
        heat_w: NdArray::filled(share.shape(), 0.0),
        electric_wh: electric_wh.unwrap_or_else(|| NdArray::filled(share.shape(), 0.0)),
        share,
        under_kh: vec![0.0; devices],
        over_kh: vec![0.0; devices],
        protection_kh: vec![0.0; devices],
        initial_share: initial_share.unwrap_or_else(|| vec![0.0; devices]),
    })
    .expect("the recorded fields belong together")
}

#[test]
fn thermal_load_wh() -> Result<(), Error> {
    let mut scenarios = Scenarios::load()?;
    replay("kernel/simulate/thermal_load_wh", |call, report| {
        let problem = scenarios.of(call)?;
        let electric_wh = call.arg("electric_wh")?.to_ndarray_f64()?;
        let result = thermal_result(
            call.arg("start_slot")?.as_usize()?,
            NdArray::filled(electric_wh.shape(), 0.0),
            None,
            Some(electric_wh),
            None,
        );
        report.add(compare_outcome(
            call,
            simulate::thermal_load_wh(problem, &result),
        ));
        Ok(())
    })
}

#[test]
fn started() -> Result<(), Error> {
    replay("kernel/simulate/started", |call, report| {
        let result = thermal_result(
            0,
            call.arg("share")?.to_ndarray_f64()?,
            None,
            None,
            Some(tuple(call, "initial_share")?),
        );
        report.add(compare_outcome(
            call,
            result.started().map(|started| Value::from(&started)),
        ));
        Ok(())
    })
}

#[test]
fn state_at() -> Result<(), Error> {
    replay("kernel/simulate/state_at", |call, report| {
        let temperature_c = call
            .arg("temperature_c")?
            .as_list()?
            .iter()
            .map(Value::to_ndarray_f64)
            .collect::<Result<_, _>>()?;
        let result = thermal_result(
            call.arg("start_slot")?.as_usize()?,
            call.arg("share")?.to_ndarray_f64()?,
            Some(temperature_c),
            None,
            Some(tuple(call, "initial_share")?),
        );
        let actual = result.state_at(call.arg("slot")?.as_usize()?);
        report.add(compare_outcome(
            call,
            actual.map(|start| thermal_start_value(&start)),
        ));
        Ok(())
    })
}
