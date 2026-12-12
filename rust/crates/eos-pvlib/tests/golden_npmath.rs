//! Replays `pvlib/npmath`: numpy element functions against the Rust forms this crate uses.

mod common;

use common::{array, floats, number};
use eos_numeric::np;
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::npmath;

/// Returns the Rust form of a numpy function of one argument.
fn unary(name: &str) -> fn(f64) -> f64 {
    match name {
        "sin" => f64::sin,
        "cos" => f64::cos,
        "tan" => f64::tan,
        "arcsin" => f64::asin,
        "arccos" => f64::acos,
        "arctan" => f64::atan,
        "exp" => f64::exp,
        "log" => f64::ln,
        "log1p" => f64::ln_1p,
        "expm1" => f64::exp_m1,
        "radians" => npmath::radians,
        "degrees" => npmath::degrees,
        "sqrt" => f64::sqrt,
        "sign" => npmath::sign,
        other => panic!("no Rust form for np.{other}"),
    }
}

/// Returns the Rust form of a numpy function of two arguments.
fn binary(name: &str) -> fn(f64, f64) -> f64 {
    match name {
        "arctan2" => f64::atan2,
        "remainder" => npmath::remainder,
        "maximum" => np::maximum,
        "minimum" => np::minimum,
        "fmax" => npmath::fmax,
        "fmin" => npmath::fmin,
        other => panic!("no Rust form for np.{other}"),
    }
}

fn replay_unary(case: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(case)?.calls {
        let function = unary(call.arg("name")?.as_str()?);
        let actual: Vec<f64> = floats(call, "x")?.into_iter().map(function).collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn unary_arrays() -> Result<(), Error> {
    replay_unary("pvlib/npmath/unary")
}

#[test]
fn unary_scalars() -> Result<(), Error> {
    replay_unary("pvlib/npmath/unary_scalars")
}

#[test]
fn binary_arrays() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/npmath/binary")?.calls {
        let function = binary(call.arg("name")?.as_str()?);
        let a = floats(call, "a")?;
        let b = floats(call, "b")?;
        let actual: Vec<f64> = a.iter().zip(&b).map(|(&a, &b)| function(a, b)).collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn power_of_arrays() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/npmath/power")?.calls {
        let x = floats(call, "x")?;
        let actual: Vec<f64> = match call.arg("exponent")? {
            // An exponent array that is not one broadcast value is pow for every element.
            exponents @ Value::Array(_) => x
                .iter()
                .zip(exponents.to_f64s()?)
                .map(|(&x, exponent)| npmath::power_scalar(x, exponent))
                .collect(),
            exponent => {
                let exponent = number(exponent)?;
                x.iter()
                    .map(|&x| npmath::power_array(x, exponent))
                    .collect()
            }
        };
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn power_of_scalars() -> Result<(), Error> {
    for case in ["pvlib/npmath/power_scalars", "pvlib/npmath/power_floats"] {
        let mut report = Report::new();
        for call in &Case::load(case)?.calls {
            let exponent = number(call.arg("exponent")?)?;
            let actual: Vec<f64> = floats(call, "x")?
                .into_iter()
                .map(|x| npmath::power_scalar(x, exponent))
                .collect();
            report.add(call.compare_result(array(&actual)));
        }
        report.finish();
    }
    Ok(())
}
