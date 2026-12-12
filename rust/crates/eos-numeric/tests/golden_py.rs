//! Replays the golden cases of the scalar operations of Python and numba compiled code.

use eos_numeric::py::{self, ZeroDivisionError};
use eos_parity::{Call, Case, Error, Report, Value};

/// Returns the arguments `a` and `b` of a call as pairs.
fn float_pairs(call: &Call) -> Result<Vec<(f64, f64)>, Error> {
    let (a, b) = (call.arg("a")?.to_f64s()?, call.arg("b")?.to_f64s()?);
    Ok(a.into_iter().zip(b).collect())
}

#[test]
fn min_and_max_are_those_of_python_and_numba() -> Result<(), Error> {
    let mut report = Report::new();
    for name in ["numeric/njit_min_max", "numeric/python_min_max"] {
        for call in &Case::load(name)?.calls {
            let pairs = float_pairs(call)?;
            let min: Vec<f64> = pairs.iter().map(|&(a, b)| py::min(a, b)).collect();
            let max: Vec<f64> = pairs.iter().map(|&(a, b)| py::max(a, b)).collect();
            report.add(call.compare_result(Value::map([("min", min), ("max", max)])));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn true_div_raises_like_python_and_numba() -> Result<(), Error> {
    let mut report = Report::new();
    for name in ["numeric/njit_true_div", "numeric/python_true_div"] {
        for call in &Case::load(name)?.calls {
            let (a, b) = (call.arg("a")?.as_f64()?, call.arg("b")?.as_f64()?);
            let outcome = py::true_div(a, b).map_err(|_| ZeroDivisionError::NAME);
            report.add(call.compare_outcome(outcome));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn the_division_of_numpy_scalars_is_the_plain_division() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_true_div")?.calls {
        let (a, b) = (call.arg("a")?.as_f64()?, call.arg("b")?.as_f64()?);
        report.add(call.compare_result(a / b));
    }
    report.finish();
    Ok(())
}

#[test]
fn floor_div_and_modulo_of_ints_are_those_of_python_and_numba() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "numeric/njit_floor_div_mod_int",
        "numeric/python_floor_div_mod_int",
    ] {
        for call in &Case::load(name)?.calls {
            let (a, b) = (call.arg("a")?.to_i64s()?, call.arg("b")?.to_i64s()?);
            let pairs = a.iter().zip(&b);
            let floor_div: Vec<i64> = pairs
                .clone()
                .map(|(&a, &b)| py::floor_div_int(a, b).unwrap())
                .collect();
            let modulo: Vec<i64> = pairs
                .map(|(&a, &b)| py::modulo_int(a, b).unwrap())
                .collect();
            let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
            report.add(call.compare_result(actual));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn floor_div_and_modulo_of_floats_are_those_of_python_and_numba() -> Result<(), Error> {
    let mut report = Report::new();
    for name in [
        "numeric/njit_floor_div_mod_float",
        "numeric/python_floor_div_mod_float",
    ] {
        for call in &Case::load(name)?.calls {
            let pairs = float_pairs(call)?;
            let floor_div: Vec<f64> = pairs
                .iter()
                .map(|&(a, b)| py::floor_div(a, b).unwrap())
                .collect();
            let modulo: Vec<f64> = pairs
                .iter()
                .map(|&(a, b)| py::modulo(a, b).unwrap())
                .collect();
            let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
            report.add(call.compare_result(actual));
        }
    }
    report.finish();
    Ok(())
}

#[test]
fn a_zero_divisor_is_an_error() {
    assert_eq!(py::floor_div(7.0, 0.0), Err(ZeroDivisionError));
    assert_eq!(py::modulo(7.0, -0.0), Err(ZeroDivisionError));
    assert_eq!(py::floor_div_int(7, 0), Err(ZeroDivisionError));
    assert_eq!(py::modulo_int(7, 0), Err(ZeroDivisionError));
    assert_eq!(ZeroDivisionError.to_string(), "division by zero");
}

#[test]
fn int_of_compiled_code_is_that_of_numba_on_x86_64() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_int")?.calls {
        let actual: Vec<i64> = call
            .arg("x")?
            .to_f64s()?
            .into_iter()
            .map(py::njit_int)
            .collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn int_and_round_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_int")?.calls {
        let x = call.arg("x")?.to_f64s()?;
        let actual: Vec<i64> = x.into_iter().map(|x| py::int(x).unwrap()).collect();
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/python_round")?.calls {
        let x = call.arg("x")?.to_f64s()?;
        let actual: Vec<i64> = x.into_iter().map(|x| py::round(x).unwrap()).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn values_without_a_64_bit_int_have_no_python_int() {
    for x in [
        f64::NAN,
        f64::INFINITY,
        f64::NEG_INFINITY,
        1e30,
        -1e30,
        9_223_372_036_854_775_808.0,
    ] {
        assert_eq!(py::int(x), None, "{x}");
        assert_eq!(py::round(x), None, "{x}");
    }
    assert_eq!(py::int(-9_223_372_036_854_775_808.0), Some(i64::MIN));
}

#[test]
fn round_to_decimals_is_that_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_round_digits")?.calls {
        let ndigits = call.arg("ndigits")?.as_usize()?;
        let x = call.arg("x")?.to_f64s()?;
        let actual: Vec<f64> = x
            .into_iter()
            .map(|x| py::round_digits(x, ndigits))
            .collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn the_builtin_sum_is_that_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_sum")?.calls {
        let values: Vec<f64> = call
            .arg("values")?
            .as_list()?
            .iter()
            .map(Value::as_f64)
            .collect::<Result<_, _>>()?;
        report.add(call.compare_result(py::sum(&values)));
    }
    report.finish();
    Ok(())
}

/// A power with a fixed exponent.
type Power = fn(f64) -> f64;

/// `x ** y` with the exponent written as a constant, as ported code writes it.
const POWERS: [(f64, Power); 7] = [
    (2.0, |x| py::pow(x, 2.0)),
    (0.5, |x| py::pow(x, 0.5)),
    (3.0, |x| py::pow(x, 3.0)),
    (-1.0, |x| py::pow(x, -1.0)),
    (1.5, |x| py::pow(x, 1.5)),
    (0.0, |x| py::pow(x, 0.0)),
    (1.0, |x| py::pow(x, 1.0)),
];

#[test]
fn pow_is_that_of_python_also_for_constant_exponents() -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load("numeric/python_pow")?;
    assert_eq!(case.calls.len(), POWERS.len());
    for call in &case.calls {
        let y = call.arg("y")?.as_f64()?;
        let (_, power) = POWERS
            .iter()
            .find(|(exponent, _)| *exponent == y)
            .unwrap_or_else(|| panic!("{}: no power for the exponent {y}", call.place()));
        let actual: Vec<f64> = call.arg("x")?.to_f64s()?.into_iter().map(power).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn the_pow_case_holds_values_where_pow_is_not_the_product_or_the_root() -> Result<(), Error> {
    for (label, simple) in [
        ("exponent 2.0", (|x| x * x) as Power),
        ("exponent 0.5", f64::sqrt),
    ] {
        let case = Case::load("numeric/python_pow")?;
        let call = case
            .calls
            .iter()
            .find(|call| call.label == label)
            .expect("the case has a call for the exponent");
        let x = call.arg("x")?.to_f64s()?;
        let result = call.result().expect("pow returns").to_f64s()?;
        let different = x
            .iter()
            .zip(&result)
            .filter(|&(&x, &power)| simple(x).to_bits() != power.to_bits())
            .count();
        assert!(different >= 48, "{label}: only {different} values differ");
    }
    Ok(())
}

#[test]
fn pow_of_python_raises_where_the_rust_form_returns_a_float() -> Result<(), Error> {
    // `py::pow` does not raise: these are the arguments its callers must rule out.
    let mut report = Report::new();
    for call in &Case::load("numeric/python_pow_raises")?.calls {
        let (x, y) = (call.arg("x")?.as_f64()?, call.arg("y")?.as_f64()?);
        let power = py::pow(x, y);
        let outcome = if x == 0.0 && y < 0.0 {
            Err("ZeroDivisionError")
        } else if power.is_infinite() && x.is_finite() {
            Err("OverflowError")
        } else {
            Ok(power)
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
