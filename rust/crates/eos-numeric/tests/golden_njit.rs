//! Replays the golden cases of what numba compiled code computes.

use eos_numeric::py::{self, ZeroDivisionError};
use eos_numeric::{njit, np};
use eos_parity::{Array, Call, Case, Error, Report, Value};

/// Returns a float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns the results of a function for each element of the swept argument `x`.
fn each<T>(call: &Call, function: impl Fn(f64) -> T) -> Result<Vec<T>, Error> {
    let x = floats(call, "x")?;
    Ok((0..call.sweep_count()?).map(|i| function(x[i])).collect())
}

/// Returns indexes as the int64 values of numpy.
fn indexes(values: impl IntoIterator<Item = usize>) -> Vec<i64> {
    values
        .into_iter()
        .map(|index| i64::try_from(index).expect("an index fits"))
        .collect()
}

#[test]
fn min_and_max_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_min_max")?.calls {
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
fn true_div_raises_like_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_true_div")?.calls {
        let (a, b) = (call.arg("a")?.as_f64()?, call.arg("b")?.as_f64()?);
        report.add(call.compare_outcome(njit::true_div(a, b)));
    }
    report.finish();
    Ok(())
}

#[test]
fn floor_div_and_modulo_of_ints_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    let case = Case::load("numeric/njit_floor_div_mod_int")?;
    // The second call divides the smallest int by -1 and by 1.
    assert!(case.calls.iter().any(|call| call.label == "overflow"));
    for call in &case.calls {
        let (a, b) = (call.arg("a")?.to_i64s()?, call.arg("b")?.to_i64s()?);
        let elements = 0..call.sweep_count()?;
        let floor_div: Vec<i64> = elements
            .clone()
            .map(|i| njit::floor_div_int(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let modulo: Vec<i64> = elements
            .map(|i| njit::modulo_int(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    assert_eq!(njit::floor_div_int(i64::MIN, -1), Ok(0));
    assert_eq!(njit::modulo_int(i64::MIN, -1), Ok(0));
    Ok(())
}

#[test]
fn floor_div_and_modulo_of_floats_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_floor_div_mod_float")?.calls {
        let (a, b) = (floats(call, "a")?, floats(call, "b")?);
        let elements = 0..call.sweep_count()?;
        let floor_div: Vec<f64> = elements
            .clone()
            .map(|i| njit::floor_div(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let modulo: Vec<f64> = elements
            .map(|i| njit::modulo(a[i], b[i]).expect("no zero divisor"))
            .collect();
        let actual = Value::map([("floor_div", floor_div), ("mod", modulo)]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

/// Returns the outcome of `a <operation> b` of two floats or two ints in compiled code.
fn divide(operation: &str, a: &Value, b: &Value) -> Result<Value, ZeroDivisionError> {
    if let (Ok(a), Ok(b)) = (a.as_i64(), b.as_i64()) {
        return match operation {
            "/" => njit::true_div_int(a, b).map(Value::from),
            "//" => njit::floor_div_int(a, b).map(Value::from),
            _ => njit::modulo_int(a, b).map(Value::from),
        };
    }
    let (a, b) = (a.as_f64().expect("a float"), b.as_f64().expect("a float"));
    match operation {
        "/" => njit::true_div(a, b),
        "//" => njit::floor_div(a, b),
        _ => njit::modulo(a, b),
    }
    .map(Value::from)
}

#[test]
fn every_division_has_the_message_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_zero_division")?.calls {
        let operation = call.arg("operation")?.as_str()?;
        assert!(["/", "//", "%"].contains(&operation), "{}", call.place());
        report.add(call.compare_outcome(divide(operation, call.arg("a")?, call.arg("b")?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn int_round_floor_and_ceil_are_those_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_int")?.calls {
        report.add(call.compare_result(each(call, njit::int)?));
        // The older name of the same function.
        report.add(call.compare_result(each(call, py::njit_int)?));
    }
    for call in &Case::load("numeric/njit_round")?.calls {
        report.add(call.compare_result(each(call, njit::round)?));
    }
    for call in &Case::load("numeric/njit_floor_ceil")?.calls {
        let (floor, ceil) = (each(call, njit::floor)?, each(call, njit::ceil)?);
        report.add(call.compare_result(Value::map([("floor", floor), ("ceil", ceil)])));
    }
    report.finish();
    // Where Python raises, compiled code returns the smallest int.
    assert_eq!(njit::floor(f64::NAN), i64::MIN);
    assert_eq!(njit::round(f64::INFINITY), i64::MIN);
    Ok(())
}

#[test]
fn round_to_decimals_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_round_digits")?.calls {
        let ndigits = call.arg("ndigits")?.as_i64()?;
        report.add(call.compare_result(each(call, |x| njit::round_digits(x, ndigits))?));
    }
    report.finish();
    // Python rounds the exact decimal value, compiled code scales and rounds.
    assert_eq!(njit::round_digits(2.675, 2), 2.68);
    assert_eq!(py::round_digits(2.675, 2), 2.67);
    Ok(())
}

#[test]
fn pow_with_an_int_exponent_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_pow_int")?.calls {
        let n = call.arg("n")?.as_i64()?;
        let actual = each(call, |x| {
            njit::pow_int(x, n).expect("the sweep does not raise")
        })?;
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/njit_pow_literals")?.calls {
        let power = |n: i64| each(call, |x| njit::pow_int(x, n).expect("does not raise"));
        report.add(call.compare_result(Value::map([
            ("square", power(2)?),
            ("cube", power(3)?),
            ("reciprocal", power(-1)?),
            ("float_two", each(call, |x| njit::pow_const(x, 2.0))?),
        ])));
    }
    report.finish();
    Ok(())
}

#[test]
fn pow_with_a_constant_float_exponent_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    let exponents = POW_EXPONENTS;
    let (mut products, mut roots, mut reciprocals, mut ones) = (0, 0, 0, 0);
    let literals = Case::load("numeric/njit_pow_float_literals")?;
    let replaced = Case::load("numeric/njit_pow_float_literals_replaced")?;
    for call in literals.calls.iter().chain(&replaced.calls) {
        let mut entries = Vec::new();
        for (name, exponent) in exponents {
            entries.push((name, each(call, |x| njit::pow_const(x, exponent))?));
        }
        report.add(call.compare_result(Value::map(entries)));
        // The cases show the difference to pow() for each call the compiler replaces.
        let differs =
            |x: &f64, y: f64| njit::pow_const(*x, y).to_bits() != py::pow(*x, y).to_bits();
        let x = floats(call, "x")?;
        products += x.iter().filter(|x| !x.is_nan() && differs(x, 2.0)).count();
        roots += x.iter().filter(|x| !x.is_nan() && differs(x, 0.5)).count();
        reciprocals += x.iter().filter(|x| !x.is_nan() && differs(x, -1.0)).count();
        // pow() of the C library returns NaN for a signalling NaN to the power of 0.
        ones += x.iter().filter(|x| py::pow(**x, 0.0).is_nan()).count();
    }
    report.finish();
    assert!(
        products >= 48 && roots >= 48 && reciprocals >= 48 && ones >= 3,
        "{products} {roots} {reciprocals} {ones}"
    );
    Ok(())
}

/// The constant exponents of the cases of `_njit_pow_float_literals`, by name.
const POW_EXPONENTS: [(&str, f64); 8] = [
    ("two", 2.0),
    ("half", 0.5),
    ("minus_one", -1.0),
    ("three", 3.0),
    ("one_and_half", 1.5),
    ("minus_half", -0.5),
    ("one", 1.0),
    ("zero", 0.0),
];

const TWO_POW_62: f64 = 4_611_686_018_427_387_904.0;

/// The constant bases of the cases of `_njit_pow_float_bases`, by name.
const POW_BASES: [(&str, f64); 12] = [
    ("two", 2.0),
    ("four", 4.0),
    ("eight", 8.0),
    ("half", 0.5),
    ("quarter", 0.25),
    ("one", 1.0),
    ("ten", 10.0),
    ("three", 3.0),
    ("two_pow_62", TWO_POW_62),
    ("two_pow_63", TWO_POW_62 * 2.0),
    ("two_pow_minus_62", 1.0 / TWO_POW_62),
    ("two_pow_minus_63", 0.5 / TWO_POW_62),
];

#[test]
fn the_bits_of_a_pow_with_a_constant_are_those_of_compiled_code() -> Result<(), Error> {
    // The comparison of floats takes every NaN for every other one; that of ints does not.
    let mut report = Report::new();
    let (mut kept, mut turned) = (0, 0);
    for call in &Case::load("numeric/njit_pow_bits")?.calls {
        let v = floats(call, "v")?;
        let count = call.sweep_count()?;
        let bits = |function: &dyn Fn(f64) -> f64| -> Array {
            let bits: Vec<u64> = (0..count).map(|i| function(v[i]).to_bits()).collect();
            Array::from_u64(&[count], &bits)
        };
        let mut entries = Vec::new();
        for (name, exponent) in POW_EXPONENTS {
            let power = |x: f64| njit::pow_const(x, exponent);
            entries.push((format!("exponent_{name}"), bits(&power)));
        }
        for (name, base) in POW_BASES {
            let power = |y: f64| njit::pow_const_base(base, y);
            entries.push((format!("base_{name}"), bits(&power)));
        }
        report.add(call.compare_result(Value::map(entries)));
        // The case holds what the two rules are about.
        let signalling = |x: &&f64| x.is_nan() && x.to_bits() & (1 << 51) == 0;
        kept += v.iter().filter(signalling).count();
        turned += v.iter().filter(|y| y.is_nan()).count();
    }
    report.finish();
    assert!(kept >= 3 && turned >= 6, "{kept} {turned}");
    Ok(())
}

#[test]
fn a_power_of_one_hands_its_base_to_the_next_power() -> Result<(), Error> {
    let mut report = Report::new();
    let mut shows = 0;
    for call in &Case::load("numeric/njit_pow_one_then")?.calls {
        let y = call.arg("y")?.as_f64()?;
        let actual = each(call, |x| py::pow(njit::pow_const(x, 1.0), y))?;
        // pow() of a signalling NaN and 0.0 is NaN, that of a quiet one is 1.0.
        shows += usize::from(y == 0.0 && actual.iter().any(|power| power.is_nan()));
        report.add(call.compare_result(actual));
    }
    report.finish();
    assert!(shows >= 2, "only {shows} calls tell x from pow(x, 1.0)");
    Ok(())
}

#[test]
fn pow_with_a_constant_float_base_is_that_of_compiled_code() -> Result<(), Error> {
    let bases = POW_BASES;
    let mut report = Report::new();
    let mut differ = [0_usize; 12];
    for call in &Case::load("numeric/njit_pow_float_bases")?.calls {
        let y = floats(call, "y")?;
        let count = call.sweep_count()?;
        let mut entries = Vec::new();
        for (index, (name, base)) in bases.into_iter().enumerate() {
            let powers: Vec<f64> = (0..count)
                .map(|i| njit::pow_const_base(base, y[i]))
                .collect();
            differ[index] += (0..count)
                .filter(|&i| powers[i].to_bits() != py::pow(base, y[i]).to_bits())
                .filter(|&i| !(powers[i].is_nan() && py::pow(base, y[i]).is_nan()))
                .count();
            entries.push((name, powers));
        }
        report.add(call.compare_result(Value::map(entries)));
    }
    report.finish();
    // Each replaced base shows the difference to pow(); the bases that stay pow() do not.
    for (index, (name, _)) in bases.into_iter().enumerate() {
        let replaced = !matches!(name, "ten" | "three" | "two_pow_63" | "two_pow_minus_63");
        let expected = if !replaced {
            0..=0
        } else if name == "one" {
            3..=usize::MAX
        } else {
            24..=usize::MAX
        };
        assert!(
            expected.contains(&differ[index]),
            "{name}: {} differ",
            differ[index]
        );
    }
    Ok(())
}

#[test]
fn a_conditional_expression_returns_its_second_operand_for_ties() -> Result<(), Error> {
    let mut report = Report::new();
    let mut differ = 0;
    for call in &Case::load("numeric/njit_select_smaller")?.calls {
        let (a, b) = (floats(call, "a")?, floats(call, "b")?);
        let elements = 0..call.sweep_count()?;
        // `a if a < b else b` is the same expression in Rust, and it is not `min(a, b)`.
        let select: Vec<f64> = elements
            .clone()
            .map(|i| if a[i] < b[i] { a[i] } else { b[i] })
            .collect();
        let min: Vec<f64> = elements.map(|i| py::min(a[i], b[i])).collect();
        differ += select
            .iter()
            .zip(&min)
            .filter(|(select, min)| select.to_bits() != min.to_bits())
            .count();
        report.add(call.compare_result(Value::map([("select", select), ("min", min)])));
    }
    report.finish();
    assert!(differ >= 10, "only {differ} pairs tell the two apart");
    Ok(())
}

#[test]
fn divmod_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_divmod")?.calls {
        let (a, b) = (call.arg("a")?, call.arg("b")?);
        let outcome = if let (Ok(a), Ok(b)) = (a.as_i64(), b.as_i64()) {
            njit::divmod_int(a, b).map(|(quotient, rest)| Value::list([quotient, rest]))
        } else {
            njit::divmod(a.as_f64()?, b.as_f64()?)
                .map(|(quotient, rest)| Value::list([quotient, rest]))
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    assert_eq!(njit::divmod_int(i64::MIN, -1), Ok((0, 0)));
    Ok(())
}

#[test]
fn pow_with_a_negative_int_exponent_raises_like_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_pow_raises")?.calls {
        let (x, n) = (call.arg("x")?.as_f64()?, call.arg("n")?.as_i64()?);
        let outcome = match call.arg("form")?.as_str()? {
            "variable" => njit::pow_int(x, n),
            "literal reciprocal" => {
                assert_eq!(n, -1, "{}", call.place());
                njit::pow_int(x, -1)
            }
            "float exponent" =>
            {
                #[allow(clippy::cast_precision_loss)]
                Ok(py::pow(x, n as f64))
            }
            other => panic!("{}: form {other:?}", call.place()),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn clip_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_clip")?.calls {
        let (low, high) = (call.arg("low")?.as_f64()?, call.arg("high")?.as_f64()?);
        let x = floats(call, "x")?;
        let actual: Vec<f64> = x.into_iter().map(|x| njit::clip(x, low, high)).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    // A NaN bound: compiled code skips it, numpy returns NaN.
    assert_eq!(njit::clip(2.0, f64::NAN, 1.0), 1.0);
    assert!(np::clip(2.0, f64::NAN, 1.0).is_nan());
    Ok(())
}

#[test]
fn searchsorted_is_that_of_compiled_code() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/njit_searchsorted")?.calls {
        let (a, v) = (floats(call, "a")?, floats(call, "v")?);
        let left = indexes(v.iter().map(|&v| np::searchsorted_left(&a, v)));
        let right = indexes(v.iter().map(|&v| np::searchsorted_right(&a, v)));
        report.add(call.compare_result(Value::map([("left", left), ("right", right)])));
    }
    report.finish();
    Ok(())
}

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
