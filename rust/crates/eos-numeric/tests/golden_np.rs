//! Replays the golden cases of the numpy functions.

use eos_numeric::np;
use eos_parity::{Case, Error, Report, Value};

#[test]
fn interp_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_interp")?.calls {
        let (xp, fp) = (call.arg("xp")?.to_f64s()?, call.arg("fp")?.to_f64s()?);
        let x = call.arg("x")?.to_f64s()?;
        let actual: Vec<f64> = x.into_iter().map(|x| np::interp(x, &xp, &fp)).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn sum_and_mean_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_sum")?.calls {
        report.add(call.compare_result(np::sum(&call.arg("values")?.to_f64s()?)));
    }
    for call in &Case::load("numeric/numpy_mean")?.calls {
        report.add(call.compare_result(np::mean(&call.arg("values")?.to_f64s()?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn sums_along_an_axis_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_sum_axis")?.calls {
        let values = call.arg("values")?.to_ndarray_f64()?;
        let actual = match call.arg("axis")?.as_i64()? {
            0 => np::sum_axis0(&values),
            _ => np::sum_axis1(&values),
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn linspace_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_linspace")?.calls {
        let (start, stop) = (call.arg("start")?.as_f64()?, call.arg("stop")?.as_f64()?);
        let actual = np::linspace(start, stop, call.arg("num")?.as_usize()?);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn clip_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_clip")?.calls {
        let (low, high) = (call.arg("low")?.as_f64()?, call.arg("high")?.as_f64()?);
        let x = call.arg("x")?.to_f64s()?;
        let actual: Vec<f64> = x.into_iter().map(|x| np::clip(x, low, high)).collect();
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/numpy_clip_scalar")?.calls {
        let (low, high) = (call.arg("low")?.as_f64()?, call.arg("high")?.as_f64()?);
        report.add(call.compare_result(np::clip(call.arg("x")?.as_f64()?, low, high)));
    }
    report.finish();
    Ok(())
}

#[test]
fn pow_of_an_array_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_pow")?.calls {
        let y = call.arg("y")?.as_f64()?;
        // numpy has its own loops for these exponents, all others are pow().
        let power: Box<dyn Fn(f64) -> f64> = match y {
            2.0 => Box::new(|x| x * x),
            0.5 => Box::new(f64::sqrt),
            -1.0 => Box::new(|x| 1.0 / x),
            1.0 => Box::new(|x| x),
            0.0 => Box::new(|_| 1.0),
            _ => Box::new(move |x| eos_numeric::py::pow(x, y)),
        };
        let actual: Vec<f64> = call.arg("x")?.to_f64s()?.into_iter().map(power).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn maximum_and_minimum_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_maximum_minimum")?.calls {
        let (a, b) = (call.arg("a")?.to_f64s()?, call.arg("b")?.to_f64s()?);
        let pairs = || a.iter().zip(&b);
        let maximum: Vec<f64> = pairs().map(|(&a, &b)| np::maximum(a, b)).collect();
        let minimum: Vec<f64> = pairs().map(|(&a, &b)| np::minimum(a, b)).collect();
        report.add(call.compare_result(Value::map([("maximum", maximum), ("minimum", minimum)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn max_and_min_of_an_array_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_max_min")?.calls {
        let values = call.arg("values")?.to_f64s()?;
        let (max, min) = (np::max(&values), np::min(&values));
        let (max, min) = (max.expect("has values"), min.expect("has values"));
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    assert_eq!(np::max(&[]), None);
    assert_eq!(np::min(&[]), None);
    Ok(())
}

#[test]
fn the_stable_argsort_is_that_of_numpy_and_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "numeric/numpy_argsort_stable",
        "numeric/njit_argsort_mergesort",
    ] {
        for call in &Case::load(name)?.calls {
            let order = np::argsort_stable(&call.arg("values")?.to_f64s()?);
            let order: Vec<i64> = order
                .into_iter()
                .map(|index| i64::try_from(index).expect("an index fits"))
                .collect();
            report.add(call.compare_result(order));
        }
    }
    report.finish();
    Ok(())
}
