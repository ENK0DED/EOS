//! Inputs for which the reference has no result of its own. Its compiled code reads or
//! writes outside an array, and what it finds or overwrites there is whatever the process
//! has in that place; a result depends on whether two NaN floats are the same Python
//! object (items of tuples that `==` compares); or an array takes more than the memory
//! bound of the port, where Python raises `MemoryError` or not by its machine. The port
//! names the cause instead (`Undefined`), and never panics.
//!
//! These calls are not recorded: Python returns another value from run to run. Their
//! neighbours that stay inside the arrays are (`objective/terminalvalue/interpolate` "one
//! point", `objective/objective/thermal_comfort_cost` "8 slots, 5 temperatures from slot
//! 6", `objective/objective/evaluate` "many: targets, plan 2 from 24").

mod support;

use eos_kernel::simulate::simulate;
use eos_numeric::NdArray;
use eos_objective::Error;
use eos_objective::objective::{held_full_charge_soc, thermal_comfort_cost};
use eos_objective::tailvalue::{TailCurveArgs, build_tail_value_curve};
use eos_objective::terminalvalue::{ValueCurve, combine_batteries, interpolate};
use eos_parity::Value;
use support::Setups;

/// Checks that a result is the error `Undefined` and that its text names the cause.
fn assert_undefined_by<T: std::fmt::Debug>(result: Result<T, Error>, cause: &str) {
    match result {
        Err(Error::Model(eos_models::Error::Undefined(text))) => {
            assert!(text.contains(cause), "{text:?} does not name {cause:?}");
        }
        other => panic!("expected Undefined for {cause:?}, got {other:?}"),
    }
}

/// Checks that a result is the error `Undefined` and that its text names the access.
fn assert_undefined<T: std::fmt::Debug>(result: Result<T, Error>, access: &str) {
    match result {
        Err(Error::Model(eos_models::Error::Undefined(text))) => assert!(
            text.contains(access) && text.contains("outside the memory of the array"),
            "{text:?} does not name {access:?}"
        ),
        other => panic!("expected Undefined for {access:?}, got {other:?}"),
    }
}

/// One point and a NaN: no comparison holds, and the slope reads the second point.
#[test]
fn interpolate_of_one_point_at_nan_reads_behind_the_points() {
    assert_undefined(interpolate(&[5.0], &[2.0], f64::NAN, false), "fp[1]");
    // A second value of `fp` exists; `xp[1]` does not (`terminalvalue.py:82`).
    assert_undefined(interpolate(&[5.0], &[2.0, 3.0], f64::NAN, false), "xp[1]");
}

/// A negative count of current values: the history is written behind the values
/// (`objective.py:514-519`), and without values `values[count - 1]` is `values[-1]`.
#[test]
fn held_full_charge_soc_writes_behind_its_values() {
    assert_undefined(held_full_charge_soc(&[], &[], -1, 50.0, 0), "values[-1]");
    assert_undefined(
        held_full_charge_soc(&[1.0, 2.0], &[], -1, f64::NAN, 0),
        "values[1]",
    );
}

/// The hours of the slot before each temperature: a trajectory longer than the hours
/// reads behind them.
#[test]
fn thermal_comfort_cost_reads_behind_the_hours() {
    let temperatures = NdArray::filled(&[7, 1], 20.0);
    let bands = [19.0; 8];
    let actual = thermal_comfort_cost(
        &temperatures,
        6,
        &bands,
        &bands,
        &[5.0; 8],
        &[0.5; 10],
        100.0,
        1000.0,
    );
    assert_undefined(actual, "hours[10]");
}

/// From the last slot the run has no slot; a vehicle judged before it reads the state of
/// charge at position 0 of the empty run (`reads_an_empty_run` in
/// `parity/targets/objective.py`).
#[test]
fn evaluate_from_the_last_slot_reads_the_empty_run_for_an_earlier_deadline()
-> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let objective = setups.objective("many", "targets")?;
    let problem = setups.problem("many")?;
    let deadline = objective
        .vehicle_deadline(0)
        .expect("a vehicle")
        .expect("a deadline");
    let slots = problem.slots();
    assert!(deadline < i128::try_from(slots).expect("a few slots"));
    let plan = setups.plan("many", &Value::from(2_i64))?;
    let full = simulate(problem, &plan, 0, None, None, None).expect("a valid plan");
    let result = simulate(problem, &plan, slots, Some(&full.final_soc_wh), None, None)
        .expect("a run of no slot");
    assert_undefined(objective.evaluate(&plan, &result, None), "soc_pct[3, 0, 0]");
    Ok(())
}

/// Curves of several batteries with a NaN point: `==` of the tuples compares the NaN items
/// by identity first.
#[test]
fn curves_with_a_nan_point_are_undefined() -> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let problem = setups.problem("many")?;
    let mut batteries = problem.batteries.clone();
    for battery in &mut batteries {
        battery.charging_efficiency_curve = Some(vec![(0.0, f64::NAN), (1.0, 0.9)]);
    }
    assert_undefined_by(
        combine_batteries(&batteries, &problem.inverters).map(|_| ()),
        "NaN",
    );
    Ok(())
}

/// A grid of 2^40 states: 8 TiB, more than the bound of the port, where numpy raises
/// `MemoryError` or allocates as its machine allows. Refused before the grid is allocated.
#[test]
fn a_grid_beyond_the_memory_bound_is_undefined() -> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let problem = setups.problem("house")?;
    let args = TailCurveArgs {
        battery: &problem.batteries[0],
        inverter: &problem.inverters[0],
        slot_duration_h: 1.0,
        prices_per_wh: &[],
        load_wh: &[],
        pv_wh: &[],
        feed_in_per_wh: &[],
        continuation: &ValueCurve::default(),
        charge_rates: &[],
        export_rates: &[],
        direct_marketing: false,
        grid_points: 1 << 40,
        grid_export_limit_w: None,
        export_capacity_by_rate_wh: None,
        pv_charge_switchable: true,
        discharge_limit: 1.0,
        grid_import_limit_w: None,
        import_excess_eur_per_wh: 0.0,
        highest_wh: None,
        pv_inverters: &[],
    };
    assert_undefined_by(build_tail_value_curve(&args), "(1099511627776,)");
    Ok(())
}

/// Final states of no battery in 2^59 rows: an empty array, whose 2^59 credits take
/// 4 EiB. numpy raises `MemoryError`; the port refuses the credit array before it
/// reserves anything (it aborted on the reservation before).
#[test]
fn credits_of_an_empty_state_matrix_beyond_the_memory_bound_are_undefined()
-> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let objective = setups.objective("house", "fixed")?;
    let final_soc = NdArray::from_vec(&[1 << 59, 0], Vec::new()).expect("an empty array");
    assert_undefined_by(
        objective.terminal_credit_many(&final_soc),
        "(576460752303423488,)",
    );
    Ok(())
}
