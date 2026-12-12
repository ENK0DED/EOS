//! Replays the golden cases of `akkudoktoreos.optimization.kernel.selfconsumption`.

mod support;

use eos_kernel::selfconsumption::{LoadTable, expected_direct_power_w, load_table};
use eos_parity::{Call, Case, Error, Report, Value};
use support::common::compare_division;
use support::replay;

/// Returns the table of a call: its arguments, or the table of the kernel if they are
/// `None`.
fn table_of(call: &Call) -> Result<Option<LoadTable>, Error> {
    if call.arg("axis")?.is_null() {
        return Ok(None);
    }
    Ok(Some(LoadTable {
        axis: call.arg("axis")?.to_f64s()?,
        levels: call.arg("levels")?.to_f64s()?,
        values: call.arg("values")?.to_ndarray_f64()?,
    }))
}

#[test]
fn the_compiled_in_table_is_the_table_of_the_reference() -> Result<(), Error> {
    let case = Case::load("kernel/selfconsumption/load_table")?;
    assert_eq!(case.calls.len(), 1);
    let call = &case.calls[0];
    let LoadTable {
        axis,
        levels,
        values,
    } = load_table();
    let mut report = Report::new();
    report.add(call.compare_result(Value::list([
        Value::from(axis.as_slice()),
        Value::from(levels.as_slice()),
        Value::from(values),
    ])));
    report.finish();
    assert!(
        std::ptr::eq(load_table(), load_table()),
        "the table is read once"
    );
    Ok(())
}

#[test]
fn expected_direct_power_w_labelled() -> Result<(), Error> {
    replay(
        "kernel/selfconsumption/expected_direct_power_w",
        |call, report| {
            let actual = expected_direct_power_w(
                call.arg("mean_load_w")?.as_f64()?,
                call.arg("pv_power_w")?.as_f64()?,
                &call.arg("axis")?.to_f64s()?,
                &call.arg("levels")?.to_f64s()?,
                &call.arg("values")?.to_ndarray_f64()?,
            );
            report.add(compare_division(call, actual));
            Ok(())
        },
    )
}

#[test]
fn expected_direct_power_w_each() -> Result<(), Error> {
    replay(
        "kernel/selfconsumption/expected_direct_power_w_each",
        |call, report| {
            let given = table_of(call)?;
            let table = given.as_ref().unwrap_or_else(|| load_table());
            let load = call.arg("mean_load_w")?.to_f64s()?;
            let pv = call.arg("pv_power_w")?.to_f64s()?;
            let actual: Vec<f64> = load
                .iter()
                .zip(&pv)
                .map(|(&load, &pv)| {
                    expected_direct_power_w(load, pv, &table.axis, &table.levels, &table.values)
                        .expect("no division by zero in a sweep")
                })
                .collect();
            report.add(call.compare_result(actual));
            Ok(())
        },
    )
}
