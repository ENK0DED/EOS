//! Replays `pvlib/npmath`: numpy element functions against the Rust forms this crate uses.

mod common;

use common::{array, floats, number};
use eos_numeric::np;
use eos_parity::{Case, Error, Report, Value};
use eos_pvlib::npmath::{self, Element};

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

/// Returns the Rust form of a numpy function of two arguments for an element of a new
/// output array.
fn binary(name: &str) -> fn(f64, f64, Element) -> f64 {
    match name {
        "arctan2" => |a, b, _| f64::atan2(a, b),
        "remainder" => |a, b, _| npmath::remainder(a, b),
        "maximum" => |a, b, _| np::maximum(a, b),
        "minimum" => |a, b, _| np::minimum(a, b),
        "fmax" => npmath::fmax_at,
        "fmin" => npmath::fmin_at,
        other => panic!("no Rust form for np.{other}"),
    }
}

/// Returns the Rust form of a numpy function of two numpy float scalars.
fn binary_scalar(name: &str) -> fn(f64, f64) -> f64 {
    match name {
        "maximum" => np::maximum,
        "minimum" => np::minimum,
        "fmax" => npmath::fmax_scalar,
        "fmin" => npmath::fmin_scalar,
        other => panic!("no Rust form for np.{other}"),
    }
}

/// Returns an argument that is an array or one float broadcast to it, at an element.
fn broadcast(value: &Value) -> Result<Box<dyn Fn(usize) -> f64>, Error> {
    Ok(match value {
        Value::Array(_) => {
            let values = value.to_f64s()?;
            Box::new(move |position| values[position])
        }
        other => {
            let value = number(other)?;
            Box::new(move |_| value)
        }
    })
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
    replay_unary("pvlib/npmath/numpy_unary")
}

#[test]
fn unary_scalars() -> Result<(), Error> {
    replay_unary("pvlib/npmath/numpy_unary_scalars")
}

#[test]
fn binary_arrays() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/npmath/numpy_binary")?.calls {
        let function = binary(call.arg("name")?.as_str()?);
        let a = floats(call, "a")?;
        let b = floats(call, "b")?;
        let length = a.len();
        let actual: Vec<f64> = a
            .iter()
            .zip(&b)
            .enumerate()
            .map(|(position, (&a, &b))| function(a, b, Element { position, length }))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn zeros_of_different_sign() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/npmath/numpy_broadcast_zero_ties")?.calls {
        let function = binary(call.arg("name")?.as_str()?);
        let (a, b) = (call.arg("a")?, call.arg("b")?);
        let length = [a, b]
            .iter()
            .filter_map(|value| value.to_f64s().ok().map(|values| values.len()))
            .max()
            .expect("an array");
        let (a, b) = (broadcast(a)?, broadcast(b)?);
        let actual: Vec<f64> = (0..length)
            .map(|position| function(a(position), b(position), Element { position, length }))
            .collect();
        report.add(call.compare_result(array(&actual)));
    }
    for call in &Case::load("pvlib/npmath/numpy_scalars_zero_ties")?.calls {
        let function = binary_scalar(call.arg("name")?.as_str()?);
        let actual = function(number(call.arg("a")?)?, number(call.arg("b")?)?);
        report.add(call.compare_result(Value::np_f64(actual)));
    }
    report.finish();
    Ok(())
}

#[test]
fn power_of_arrays() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pvlib/npmath/numpy_power")?.calls {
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
    for case in [
        "pvlib/npmath/numpy_power_scalars",
        "pvlib/npmath/python_power_floats",
    ] {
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
