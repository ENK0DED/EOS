//! Replays the golden cases of the array reductions of numba compiled code.

use eos_numeric::njit;
use eos_parity::{Case, Error, Report, Value};

#[test]
fn the_sum_of_compiled_code_adds_from_left_to_right() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_array_sum")?.calls {
        let sum = njit::sum(&call.arg("values")?.to_f64s()?);
        report.add(call.compare_result(Value::map([("method", sum), ("function", sum)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn the_builtin_sum_of_numpy_scalars_adds_from_left_to_right() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_sum_numpy_scalars")?.calls {
        report.add(call.compare_result(njit::sum(&call.arg("values")?.to_f64s()?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn max_and_min_of_an_array_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_array_max_min")?.calls {
        let values = call.arg("values")?.to_f64s()?;
        let (max, min) = (njit::max(&values), njit::min(&values));
        let (max, min) = (max.expect("has values"), min.expect("has values"));
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    assert_eq!(njit::max(&[]), None);
    assert_eq!(njit::min(&[]), None);
    Ok(())
}
