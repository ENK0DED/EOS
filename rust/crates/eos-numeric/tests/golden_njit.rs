//! Replays the golden cases of what numba compiled code computes.

use eos_numeric::njit;
use eos_parity::{Array, Case, Error, Report, Value};

#[test]
fn the_sum_of_compiled_code_adds_from_left_to_right() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_array_sum")?.calls {
        let sum = njit::sum(&floats(call, "values")?);
        report.add(call.compare_result(Value::map([("method", sum), ("function", sum)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn the_builtin_sum_of_numpy_scalars_adds_from_left_to_right() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_sum_numpy_scalars")?.calls {
        report.add(call.compare_result(njit::sum(&floats(call, "values")?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_range_of_compiled_code_wraps_its_length() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_range")?.calls {
        let starts = call.arg("start")?.to_i64s()?;
        let stops = call.arg("stop")?.to_i64s()?;
        let limit = call.arg("limit")?.as_usize()?;
        let mut rows = Vec::new();
        for (&start, &stop) in starts.iter().zip(&stops) {
            let positions: Vec<i64> = njit::range(start, stop).take(limit).collect();
            let count = i64::try_from(positions.len()).expect("a few positions");
            rows.extend([
                count,
                positions.first().copied().unwrap_or(0),
                positions.last().copied().unwrap_or(0),
            ]);
        }
        report.add(call.compare_result(Array::from_i64(&[starts.len(), 3], &rows)));
    }
    report.finish();
    Ok(())
}

#[test]
fn max_and_min_of_an_array_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_array_max_min")?.calls {
        let values = floats(call, "values")?;
        let (max, min) = (njit::max(&values), njit::min(&values));
        let (max, min) = (max.expect("has values"), min.expect("has values"));
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    assert_eq!(njit::max(&[]), None);
    assert_eq!(njit::min(&[]), None);
    Ok(())
}

#[test]
fn the_stable_argsort_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_argsort_mergesort")?.calls {
        let order = np::argsort_stable(&floats(call, "values")?);
        report.add(call.compare_result(indexes(order)));
    }
    report.finish();
    Ok(())
}
