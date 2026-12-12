//! Replays the golden cases of the scalar operations of Python (not compiled code: that
//! is `golden_njit.rs`).

use eos_numeric::py::{self, ZeroDivisionError};
use eos_parity::{Call, Case, Error, Report, Value};

/// Returns a float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns the results of a function for each element of the swept argument `x`.
fn each<T>(call: &Call, function: impl Fn(f64) -> T) -> Result<Vec<T>, Error> {
    let x = floats(call, "x")?;
    Ok((0..call.sweep_count()?).map(|i| function(x[i])).collect())
}

#[test]
fn min_and_max_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_min_max")?.calls {
        let (a, b) = (floats(call, "a")?, floats(call, "b")?);
        let elements = 0..call.sweep_count()?;
        let min: Vec<f64> = elements.clone().map(|i| py::min(a[i], b[i])).collect();
        let max: Vec<f64> = elements.map(|i| py::max(a[i], b[i])).collect();
        report.add(call.compare_result(Value::map([("min", min), ("max", max)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn true_div_raises_like_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_true_div")?.calls {
        let (a, b) = (call.arg("a")?.as_f64()?, call.arg("b")?.as_f64()?);
        report.add(call.compare_outcome(py::true_div(a, b)));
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
fn floor_div_and_modulo_of_ints_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_floor_div_mod_int")?.calls {
        let (a, b) = (call.arg("a")?.to_i64s()?, call.arg("b")?.to_i64s()?);
        let elements = 0..call.sweep_count()?;
        let floor_div: Vec<i64> = elements
            .clone()
            .map(|i| py::floor_div_int(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let modulo: Vec<i64> = elements
            .map(|i| py::modulo_int(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn floor_div_and_modulo_of_floats_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_floor_div_mod_float")?.calls {
        let (a, b) = (floats(call, "a")?, floats(call, "b")?);
        let elements = 0..call.sweep_count()?;
        let floor_div: Vec<f64> = elements
            .clone()
            .map(|i| py::floor_div(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let modulo: Vec<f64> = elements
            .map(|i| py::modulo(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

/// Returns the outcome of `a <operation> b` of two Python floats or two Python ints.
fn divide(operation: &str, a: &Value, b: &Value) -> Result<Value, ZeroDivisionError> {
    if let (Ok(a), Ok(b)) = (a.as_i64(), b.as_i64()) {
        return match operation {
            "/" => py::true_div_int(a, b).map(Value::from),
            "//" => py::floor_div_int(a, b).map(Value::from),
            _ => py::modulo_int(a, b).map(Value::from),
        };
    }
    let (a, b) = (a.as_f64().expect("a float"), b.as_f64().expect("a float"));
    match operation {
        "/" => py::true_div(a, b),
        "//" => py::floor_div(a, b),
        _ => py::modulo(a, b),
    }
    .map(Value::from)
}

#[test]
fn every_division_has_the_message_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_zero_division")?.calls {
        let operation = call.arg("operation")?.as_str()?;
        assert!(["/", "//", "%"].contains(&operation), "{}", call.place());
        report.add(call.compare_outcome(divide(operation, call.arg("a")?, call.arg("b")?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn divmod_is_that_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_divmod")?.calls {
        let (a, b) = (call.arg("a")?, call.arg("b")?);
        let outcome = if let (Ok(a), Ok(b)) = (a.as_i64(), b.as_i64()) {
            py::divmod_int(a, b).map(|(quotient, rest)| Value::list([quotient, rest]))
        } else {
            py::divmod(a.as_f64()?, b.as_f64()?)
                .map(|(quotient, rest)| Value::list([quotient, rest]))
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_zero_divisor_is_an_error_with_the_message_of_its_operation() {
    let message = |error: ZeroDivisionError| error.to_string();
    assert_eq!(
        py::true_div(7.0, 0.0).map_err(message),
        Err("float division by zero".to_owned())
    );
    assert_eq!(
        py::floor_div(7.0, 0.0).map_err(message),
        Err("float floor division by zero".to_owned())
    );
    assert_eq!(
        py::modulo(7.0, -0.0).map_err(message),
        Err("float modulo by zero".to_owned())
    );
    assert_eq!(
        py::true_div_int(7, 0).map_err(message),
        Err("division by zero".to_owned())
    );
    assert_eq!(
        py::floor_div_int(7, 0).map_err(message),
        Err("integer division or modulo by zero".to_owned())
    );
    assert_eq!(
        py::modulo_int(7, 0).map_err(message),
        Err("integer modulo by zero".to_owned())
    );
    assert_eq!(ZeroDivisionError::NAME, "ZeroDivisionError");
}

#[test]
fn the_quotient_of_ints_is_rounded_once() {
    // Python: 9007199254740993 / 3. The division of the two floats gives ...330.5.
    assert_eq!(
        py::true_div_int(9_007_199_254_740_993, 3),
        Ok(3_002_399_751_580_331.0)
    );
    assert_eq!(
        py::true_div_int(i64::MIN, -1),
        Ok(9_223_372_036_854_775_808.0)
    );
    assert_eq!(py::true_div_int(i64::MIN, i64::MIN), Ok(1.0));
    assert_eq!(
        py::true_div_int(i64::MAX, 1),
        Ok(9_223_372_036_854_775_808.0)
    );
    assert_eq!(
        py::true_div_int(1, i64::MIN),
        Ok(-1.084_202_172_485_504_4e-19)
    );
    assert_eq!(
        py::true_div_int(0, -5).map(f64::to_bits),
        Ok((-0.0_f64).to_bits())
    );
    assert_eq!(py::true_div_int(-7, 2), Ok(-3.5));
}

#[test]
#[should_panic(expected = "does not fit")]
fn a_quotient_of_ints_beyond_64_bits_is_not_a_silent_wrong_result() {
    // Python: (-2**63) // -1 == 2**63, which no i64 holds. Compiled code gives 0
    // (`njit::floor_div_int`).
    let _ = py::floor_div_int(i64::MIN, -1);
}

#[test]
fn the_remainder_of_the_smallest_int_by_minus_one_is_zero() {
    assert_eq!(py::modulo_int(i64::MIN, -1), Ok(0));
}

#[test]
fn int_and_round_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_int")?.calls {
        let actual = each(call, |x| py::int(x).expect("a 64 bit int"))?;
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/python_round")?.calls {
        let actual = each(call, |x| py::round(x).expect("a 64 bit int"))?;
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
fn floor_and_ceil_are_those_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_floor_ceil")?.calls {
        let floor = each(call, |x| py::floor(x).expect("a 64 bit int"))?;
        let ceil = each(call, |x| py::ceil(x).expect("a 64 bit int"))?;
        report.add(call.compare_result(Value::map([("floor", floor), ("ceil", ceil)])));
    }
    for call in &Case::load("numeric/python_floor_ceil_raises")?.calls {
        let x = call.arg("x")?.as_f64()?;
        let outcome = match call.arg("function")?.as_str()? {
            "floor" => py::floor(x),
            "ceil" => py::ceil(x),
            other => panic!("{}: function {other:?}", call.place()),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn round_to_decimals_is_that_of_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_round_digits")?.calls {
        let ndigits = call.arg("ndigits")?.as_i64()?;
        let actual = each(call, |x| {
            py::round_ndigits(x, ndigits).expect("the sweep does not raise")
        })?;
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/python_round_raises")?.calls {
        let (x, ndigits) = (call.arg("x")?.as_f64()?, call.arg("ndigits")?.as_i64()?);
        report.add(call.compare_outcome(py::round_ndigits(x, ndigits)));
    }
    report.finish();
    Ok(())
}

#[test]
fn round_to_many_decimals_returns_the_value() {
    // The digit counts no float has: Python returns the value itself.
    assert_eq!(py::round_digits(1.0, 65536), 1.0);
    assert_eq!(py::round_digits(2.675, 400), 2.675);
    assert_eq!(py::round_digits(2.675, 2), 2.67);
    assert_eq!(py::round_ndigits(1.0, i64::MAX), Ok(1.0));
    assert_eq!(
        py::round_ndigits(-1.0, i64::MIN).map(f64::to_bits),
        Ok((-0.0_f64).to_bits())
    );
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
        report.add(call.compare_result(each(call, power)?));
        // The checked form agrees wherever Python does not raise.
        let checked = each(call, |x| py::pow_checked(x, y).expect("does not raise"))?;
        report.add(call.compare_result(checked));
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
        let case = Case::inspect("numeric/python_pow")?;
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
fn pow_raises_like_python() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/python_pow_raises")?.calls {
        let (x, y) = (call.arg("x")?.as_f64()?, call.arg("y")?.as_f64()?);
        report.add(call.compare_outcome(py::pow_checked(x, y)));
    }
    report.finish();
    Ok(())
}
