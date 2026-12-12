//! Inputs for which the reference has no result of its own. Its compiled code reads
//! outside an array, and what it finds there is whatever the process has in that place;
//! or a result depends on whether two NaN floats are the same Python object (a key of a
//! dict, an item of a tuple that `==` compares). The port names the cause instead
//! (`Undefined`), and never panics.
//!
//! These calls are not recorded: Python returns another value from run to run. Their
//! neighbours that stay inside the arrays are (`objective/terminalvalue/interpolate` "one
//! point", `objective/objective/thermal_comfort_cost` "8 slots, 5 temperatures from slot
//! 6", `objective/objective/evaluate` "many: targets, plan 2 from 24").

mod support;

use eos_kernel::simulate::simulate;
use eos_numeric::NdArray;
use eos_objective::Error;
use eos_objective::objective::Objective;
use eos_objective::objective::thermal_comfort_cost;
use eos_objective::terminalvalue::{combine_batteries, interpolate};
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
    assert!(deadline < i64::try_from(slots).expect("a few slots"));
    let plan = setups.plan("many", &Value::from(2_i64))?;
    let full = simulate(problem, &plan, 0, None, None, None).expect("a valid plan");
    let result = simulate(problem, &plan, slots, Some(&full.final_soc_wh), None, None)
        .expect("a run of no slot");
    assert_undefined(objective.evaluate(&plan, &result, None), "soc_pct[3, 0, 0]");
    Ok(())
}

/// Two NaN export levels of the lookahead are keys of a dict: one key if they are the same
/// float object, two otherwise.
#[test]
fn two_nan_export_levels_are_undefined() -> Result<(), eos_parity::Error> {
    let mut setups = Setups::load()?;
    let mut settings = setups
        .settings("many+tail", "lookahead")?
        .expect("settings of a lookahead");
    settings.terminal_value.tail_export_rates = vec![f64::NAN, 1.0, f64::NAN];
    let problem = setups.problem("many+tail")?;
    assert!(
        problem.direct_marketing,
        "the levels count with direct marketing only"
    );
    assert_undefined_by(
        Objective::new(problem, Some(settings)).map(|_| ()),
        "two NaN export levels",
    );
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
