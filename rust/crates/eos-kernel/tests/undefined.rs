//! Inputs for which the reference has no result of its own: its compiled code reads or
//! writes outside an array, and what it finds there is whatever the process has in that
//! place. The port names the access instead (`Undefined`), and never panics.
//!
//! These calls are not recorded: Python returns another value from run to run, or ends
//! with a corrupted heap. Their neighbours that stay inside the arrays are recorded (the
//! scenarios `spill...` of `parity/targets/kernelscenarios.py`, the totals of another width
//! of `kernel/core/run_batch`).

mod support;

use eos_kernel::core::{self, BatchPlanArrays, N_TOTALS};
use eos_kernel::simulate::{self, ThermalStart};
use eos_kernel::{Plan, PlanningProblem};
use eos_models::Error;
use eos_numeric::NdArray;
use support::Scenarios;

/// Checks that a result is the error `Undefined` and that its text names the access.
fn assert_undefined<T: std::fmt::Debug>(result: Result<T, Error>, access: &str) {
    match result {
        Err(Error::Undefined(text)) => assert!(
            text.contains(access) && text.contains("outside the memory of the array"),
            "{text:?} does not name {access:?}"
        ),
        other => panic!("expected Undefined for {access:?}, got {other:?}"),
    }
}

/// Returns `count` idle plans of a problem as the arrays of `run_batch`.
fn idle_batch(problem: &PlanningProblem, count: usize) -> [NdArray<f64>; 5] {
    let slots = problem.slots();
    let batteries = problem.batteries.len();
    let of = |rows: usize, value: f64| NdArray::filled(&[count, rows, slots], value);
    [
        of(batteries, 0.0),
        of(batteries, 1.0),
        of(batteries, 1.0),
        of(batteries, 0.0),
        of(problem.vehicles.len(), 0.0),
    ]
}

/// Arrays that numpy and numba accept by their dimensions and that take more memory than
/// a machine has: Python raises MemoryError on the machine of the golden cases, and what
/// it does elsewhere depends on that machine. The sizes numpy and numba refuse themselves
/// are recorded (`kernel/problem/idle_cycles`, `kernel/core/run_batch_given`).
#[test]
fn arrays_of_more_memory_than_the_bound_are_undefined() -> Result<(), eos_parity::Error> {
    let memory = |result: Result<(), Error>, shape: &str| match result {
        Err(Error::Undefined(text)) => assert!(
            text.contains(&format!("an array of shape {shape} takes")),
            "{text:?} does not name {shape}"
        ),
        other => panic!("expected Undefined for {shape}, got {other:?}"),
    };
    let scenarios = Scenarios::load()?;
    // 2^57 cycles of the appliance of the problem house: start slots of 2^60 bytes.
    let mut args = scenarios.args("house")?;
    args.appliance_cycles = vec![1 << 57];
    let problem = PlanningProblem::new(args).expect("any number of cycles is a problem");
    memory(Plan::idle(&problem).map(|_| ()), "(1, 144115188075855872)");
    // Storage fields of 2^40 rows without a column: run_batch makes the results of one
    // plan for that many storages.
    let bare = PlanningProblem::new(scenarios.args("bare")?).expect("a recorded problem");
    let inputs = simulate::kernel_arguments(&bare, None).expect("the arrays of the problem");
    let fields = NdArray::filled(&[1 << 40, 0], 0.0);
    let inputs = core::KernelInputs {
        s_fields: &fields,
        ..inputs
    };
    let empty = NdArray::filled(&[0, 0, 1], 0.0);
    let starts = NdArray::filled(&[0, 0, 1], -1);
    let plans = BatchPlanArrays {
        plans_grid_charge: &empty,
        plans_discharge_limit: &empty,
        plans_pv_charge: &empty,
        plans_export: &empty,
        plans_vehicle_charge: &empty,
        plans_starts: &starts,
    };
    let mut totals = NdArray::filled(&[0, N_TOTALS], 0.0);
    memory(
        core::run_batch(&[], &inputs, &plans, &mut totals),
        "(1099511627776, 9, 1)",
    );
    // No slot and 2^58 storages: the results of one plan, (2^58, 9, 0), are an empty array
    // for numba, which multiplies the dimensions in their order (numpy refuses that shape:
    // its other dimensions take more bytes than 63 bits count). The states of charge of
    // one plan, 2^58 floats, are the allocation that fails (measured: MemoryError).
    let fields = NdArray::filled(&[1 << 58, 0], 0.0);
    let inputs = core::KernelInputs {
        s_fields: &fields,
        pv: &[],
        ..inputs
    };
    memory(
        core::run_batch(&[], &inputs, &plans, &mut totals),
        "(288230376151711744,)",
    );
    Ok(())
}

/// A load of NaN makes the index of the discharging efficiency the smallest int. With a
/// vehicle behind the battery that lands on the vehicle's first table (the recorded
/// scenario `spillnext`); without one it lands behind the tables of the problem.
#[test]
fn a_table_read_behind_the_last_storage_is_undefined() -> Result<(), eos_parity::Error> {
    let scenarios = Scenarios::load()?;
    let mut args = scenarios.args("spillnext")?;
    args.vehicles.clear();
    let problem = PlanningProblem::new(args).expect("a problem the reference builds");
    let result = simulate::simulate(
        &problem,
        &Plan::idle(&problem).expect("the arrays of a small problem"),
        0,
        None,
        None,
        None,
    );
    assert_undefined(
        result,
        "reads tables[0, 3, -9223372036854775808] of shape (1, 4, 101)",
    );
    Ok(())
}

/// The totals of the last plan end behind a buffer whose rows have fewer than six values.
/// (With rows to spare they stay inside: the recorded call "totals of three columns and
/// four rows".)
#[test]
fn totals_behind_a_narrow_buffer_are_undefined() -> Result<(), eos_parity::Error> {
    let mut scenarios = Scenarios::load()?;
    let problem = scenarios.problem("many")?;
    let inputs = simulate::kernel_arguments(problem, None).expect("the arrays of the problem");
    let [
        grid_charge,
        discharge_limit,
        pv_charge,
        export,
        vehicle_charge,
    ] = idle_batch(problem, 2);
    let cycles = problem.appliance_cycles.iter().copied().max().unwrap_or(1);
    let starts = NdArray::filled(&[2, problem.appliances.len(), cycles], -1);
    let plans = BatchPlanArrays {
        plans_grid_charge: &grid_charge,
        plans_discharge_limit: &discharge_limit,
        plans_pv_charge: &pv_charge,
        plans_export: &export,
        plans_vehicle_charge: &vehicle_charge,
        plans_starts: &starts,
    };
    let soc_start = simulate::initial_state(problem).expect("the state of the problem");

    let mut narrow = NdArray::filled(&[2, N_TOTALS - 1], -1.0);
    let result = core::run_batch(&soc_start, &inputs, &plans, &mut narrow);
    assert_undefined(result, "writes totals[5] of shape (5,)");
    // The first plan and the values of the second one that fit are written, as in Python.
    assert!(narrow.as_slice().iter().all(|&total| total != -1.0));

    let mut short = NdArray::filled(&[1, N_TOTALS], -1.0);
    let result = core::run_batch(&soc_start, &inputs, &plans, &mut short);
    assert_undefined(result, "writes totals[0] of shape (6,)");

    let mut totals = NdArray::filled(&[2, N_TOTALS], -1.0);
    let result = core::run_batch(&soc_start[..1], &inputs, &plans, &mut totals);
    assert_undefined(result, "reads soc_start[1] of shape (1,)");
    Ok(())
}

/// A start state with more temperatures than the device has states is written behind the
/// first row of the trajectory, and for the last row behind the trajectory.
#[test]
fn a_start_state_of_too_many_temperatures_is_undefined() -> Result<(), eos_parity::Error> {
    let mut scenarios = Scenarios::load()?;
    let problem = scenarios.problem("heated")?;
    let mut start = simulate::initial_thermal_state(problem);
    let states = start.temperature_c[0].len();
    let rows = problem.slots() + 1;
    start.temperature_c[0].extend(vec![20.0; rows * states]);
    let plan = Plan::idle(problem).expect("the arrays of a small problem");
    let result = simulate::simulate_thermal(problem, &plan, 0, Some(&start));
    assert_undefined(
        result,
        &format!(
            "writes temperatures[0, {}] of shape ({rows}, {states})",
            rows * states
        ),
    );
    let result = simulate::simulate(problem, &plan, 0, None, Some(&start), None);
    assert_undefined(result, "writes temperatures[0, ");
    Ok(())
}

/// A heat row with more slots than the horizon makes the thermal run go on behind the
/// arrays of the device.
#[test]
fn a_heat_row_longer_than_the_horizon_is_undefined() -> Result<(), eos_parity::Error> {
    let mut scenarios = Scenarios::load()?;
    let problem = scenarios.problem("heated")?;
    let mut plan = Plan::idle(problem).expect("the arrays of a small problem");
    plan.thermal_heat_w = NdArray::filled(&[problem.thermal.len(), problem.slots() + 1], 0.0);
    let start = ThermalStart {
        temperature_c: simulate::initial_thermal_state(problem).temperature_c,
        share: vec![0.0; problem.thermal.len()],
    };
    let result = simulate::simulate_thermal(problem, &plan, 0, Some(&start));
    assert_undefined(result, "reads ");
    let result = simulate::shared_thermal_load(problem, &[plan.clone(), plan]);
    assert_undefined(result, "reads ");
    Ok(())
}
