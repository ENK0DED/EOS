//! Replays the golden cases of the numpy functions (outside compiled code).

use eos_numeric::{NdArray, np, py};
use eos_parity::{Array, Call, Case, Error, Exception, Layout, Report, Value};

/// Returns a float array argument of a call.
fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?.to_f64s()
}

/// Returns indexes as the int64 values of numpy.
fn indexes(values: impl IntoIterator<Item = usize>) -> Vec<i64> {
    values
        .into_iter()
        .map(|index| i64::try_from(index).expect("an index fits"))
        .collect()
}

/// Returns the transpose of an array of two dimensions.
fn transpose(values: &NdArray<f64>) -> NdArray<f64> {
    let (rows, columns) = (values.shape()[0], values.shape()[1]);
    let mut data = Vec::with_capacity(values.len());
    for column in 0..columns {
        for row in 0..rows {
            data.push(values[[row, column]]);
        }
    }
    NdArray::from_vec(&[columns, rows], data).expect("as many elements")
}

/// An array argument of two dimensions as numpy reduces it.
///
/// numpy walks an array in the order of its memory. An array in Fortran order reduces
/// like its transpose in C order with the other axis, so that is what a port computes.
struct Matrix {
    /// The array in C order, transposed if the recorded array is in Fortran order.
    values: NdArray<f64>,
    /// Whether `values` is the transpose.
    transposed: bool,
}

impl Matrix {
    fn of(call: &Call, name: &str) -> Result<Self, Error> {
        let array = call.arg(name)?.as_array()?;
        match array.layout() {
            Layout::C => Ok(Self {
                values: array.to_ndarray_f64()?,
                transposed: false,
            }),
            Layout::Fortran => Ok(Self {
                values: transpose(&array.in_c_order().to_ndarray_f64()?),
                transposed: true,
            }),
            Layout::Strided(strides) => Err(Error::Value(format!(
                "{}: no rule for an array with the strides {strides:?}",
                call.place()
            ))),
        }
    }

    /// Returns the axis of `values` that is the given axis of the recorded array.
    fn axis(&self, axis: i64) -> i64 {
        if self.transposed { 1 - axis } else { axis }
    }
}

#[test]
fn interp_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_interp")?.calls {
        let (xp, fp) = (floats(call, "xp")?, floats(call, "fp")?);
        let x = floats(call, "x")?;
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
        report.add(call.compare_result(np::sum(&floats(call, "values")?)));
    }
    for call in &Case::load("numeric/numpy_mean")?.calls {
        report.add(call.compare_result(np::mean(&floats(call, "values")?)));
    }
    report.finish();
    Ok(())
}

#[test]
fn sums_along_an_axis_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let mut fortran = 0;
    for call in &Case::load("numeric/numpy_sum_axis")?.calls {
        let matrix = Matrix::of(call, "values")?;
        fortran += usize::from(matrix.transposed);
        let actual = match matrix.axis(call.arg("axis")?.as_i64()?) {
            0 => np::sum_axis0(&matrix.values),
            _ => np::sum_axis1(&matrix.values),
        };
        report.add(call.compare_result(actual));
    }
    report.finish();
    assert!(fortran > 0, "the case has an array in Fortran order");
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
        let x = floats(call, "x")?;
        let actual: Vec<f64> = x.into_iter().map(|x| np::clip(x, low, high)).collect();
        report.add(call.compare_result(actual));
    }
    for call in &Case::load("numeric/numpy_clip_scalar")?.calls {
        let (low, high) = (call.arg("low")?.as_f64()?, call.arg("high")?.as_f64()?);
        report.add(call.compare_result(np::clip(call.arg("x")?.as_f64()?, low, high)));
    }
    for call in &Case::load("numeric/numpy_clip_arrays")?.calls {
        let (x, low, high) = (
            floats(call, "x")?,
            floats(call, "low")?,
            floats(call, "high")?,
        );
        let actual: Vec<f64> = (0..x.len())
            .map(|i| np::clip_arrays(x[i], low[i], high[i]))
            .collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn pow_of_an_array_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_pow")?.calls {
        let y = call.arg("y")?.as_f64()?;
        let x = floats(call, "x")?;
        let actual: Vec<f64> = x.into_iter().map(|x| np::power(x, y)).collect();
        report.add(call.compare_result(actual));
    }
    report.finish();
    Ok(())
}

#[test]
fn every_form_of_a_numpy_power_is_the_documented_one() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_power_forms")?.calls {
        let x = floats(call, "x")?;
        let count = call.sweep_count()?;
        let each =
            |power: fn(f64) -> f64| -> Vec<f64> { (0..count).map(|i| power(x[i])).collect() };
        // An array (or a numpy scalar given to np.power) with a scalar exponent takes
        // numpy's own loop for the exponent; `**` of a numpy scalar and an array of
        // exponents are pow().
        let own_square: fn(f64) -> f64 = |x| np::power(x, 2.0);
        let pow_square: fn(f64) -> f64 = |x| py::pow(x, 2.0);
        report.add(call.compare_result(Value::map([
            ("array_operator", each(own_square)),
            ("array_operator_float", each(own_square)),
            ("power_function", each(own_square)),
            ("power_function_numpy_exponent", each(own_square)),
            ("power_function_exponent_array", each(pow_square)),
            ("scalar_operator", each(pow_square)),
            ("scalar_power_function", each(own_square)),
            ("root_array_operator", each(|x| np::power(x, 0.5))),
            ("root_scalar_operator", each(|x| py::pow(x, 0.5))),
        ])));
        let differ = x
            .iter()
            .filter(|&&x| own_square(x).to_bits() != pow_square(x).to_bits())
            .count();
        assert!(differ >= 48, "only {differ} values tell the forms apart");
    }
    report.finish();
    Ok(())
}

#[test]
fn round_to_decimals_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_round_digits")?.calls {
        let ndigits = call.arg("ndigits")?.as_i64()?;
        let x = floats(call, "x")?;
        let rounded: Vec<f64> = (0..call.sweep_count()?)
            .map(|i| np::round_digits(x[i], ndigits))
            .collect();
        // np.round of an array and round() of a numpy scalar are the same.
        let actual = Value::map([("array", rounded.clone()), ("scalar", rounded)]);
        report.add(call.compare_result(actual));
    }
    report.finish();
    // Python rounds the exact decimal value, numpy scales and rounds.
    assert_eq!(np::round_digits(2.675, 2), 2.68);
    Ok(())
}

#[test]
fn maximum_and_minimum_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_maximum_minimum")?.calls {
        let (a, b) = (floats(call, "a")?, floats(call, "b")?);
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
        let values = floats(call, "values")?;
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
fn max_and_min_of_every_prefix_are_those_of_numpy() -> Result<(), Error> {
    // Every length from 1 to 200 with zeros of both signs and NaN at any position: the
    // result depends on where in the blocks of numpy's vector code a value stands.
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_max_min_prefixes")?.calls {
        let values = floats(call, "values")?;
        let lengths = 1..=call.sweep_count()?;
        let max: Vec<f64> = lengths
            .clone()
            .map(|n| np::max(&values[..n]).expect("has values"))
            .collect();
        let min: Vec<f64> = lengths
            .map(|n| np::min(&values[..n]).expect("has values"))
            .collect();
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    Ok(())
}

#[test]
fn max_and_min_of_a_view_with_a_step_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let mut differ = 0;
    for call in &Case::load("numeric/numpy_max_min_strided")?.calls {
        let step = call.arg("step")?.as_usize()?;
        let view: Vec<f64> = floats(call, "values")?.into_iter().step_by(step).collect();
        let lengths = 1..=view.len();
        let max: Vec<f64> = lengths
            .clone()
            .map(|n| np::max_strided(&view[..n]).expect("has values"))
            .collect();
        let min: Vec<f64> = lengths
            .clone()
            .map(|n| np::min_strided(&view[..n]).expect("has values"))
            .collect();
        // The same values next to each other in memory give other zeros.
        differ += lengths
            .filter(|&n| np::max(&view[..n]).map(f64::to_bits) != Some(max[n - 1].to_bits()))
            .count();
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    assert!(differ > 0, "the case does not tell a view from an array");
    Ok(())
}

#[test]
fn max_and_min_along_an_axis_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let (mut fortran, mut whole) = (0, 0);
    for call in &Case::load("numeric/numpy_max_min_axis")?.calls {
        let matrix = Matrix::of(call, "values")?;
        fortran += usize::from(matrix.transposed);
        let axis = call.arg("axis")?;
        let (max, min) = if axis.is_null() {
            // The whole array, in the order of its memory.
            whole += 1;
            let values = matrix.values.as_slice();
            let (max, min) = (np::max(values), np::min(values));
            (
                Array::from_f64(&[], &[max.expect("has values")]),
                Array::from_f64(&[], &[min.expect("has values")]),
            )
        } else {
            let (max, min) = match matrix.axis(axis.as_i64()?) {
                0 => (np::max_axis0(&matrix.values), np::min_axis0(&matrix.values)),
                _ => (np::max_axis1(&matrix.values), np::min_axis1(&matrix.values)),
            };
            (
                Array::from_f64(&[max.len()], &max),
                Array::from_f64(&[min.len()], &min),
            )
        };
        report.add(call.compare_result(Value::map([("max", max), ("min", min)])));
    }
    report.finish();
    assert!(fortran > 0 && whole > 0, "{fortran} {whole}");
    Ok(())
}

#[test]
fn searchsorted_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_searchsorted")?.calls {
        let (a, v) = (floats(call, "a")?, floats(call, "v")?);
        let left = indexes(v.iter().map(|&v| np::searchsorted_left(&a, v)));
        let right = indexes(v.iter().map(|&v| np::searchsorted_right(&a, v)));
        report.add(call.compare_result(Value::map([("left", left), ("right", right)])));
    }
    report.finish();
    // A NaN sorts after every number.
    assert_eq!(np::searchsorted_left(&[1.0, f64::NAN], f64::NAN), 1);
    assert_eq!(np::searchsorted_right(&[1.0, f64::NAN], f64::NAN), 2);
    Ok(())
}

#[test]
fn the_stable_argsort_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_argsort_stable")?.calls {
        let order = np::argsort_stable(&floats(call, "values")?);
        report.add(call.compare_result(indexes(order)));
    }
    report.finish();
    Ok(())
}

/// Returns the int32 array of the given values.
fn int32s(values: &[i32]) -> Value {
    Value::from(Array::from_i32(&[values.len()], values))
}

#[test]
fn an_int32_array_computes_in_the_documented_types() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_int32_types")?.calls {
        let values = call.arg("values")?.as_array()?.to_i32()?;
        let wide: Vec<i64> = values.iter().map(|&v| i64::from(v)).collect();
        let floats: Vec<f64> = values.iter().map(|&v| f64::from(v)).collect();
        // With itself and with a Python int the array stays int32 and wraps around.
        let add: Vec<i32> = values.iter().map(|&v| v.wrapping_add(v)).collect();
        let times_int: Vec<i32> = values.iter().map(|&v| v.wrapping_mul(2)).collect();
        let floor_div: Vec<i32> = wide
            .iter()
            .map(|&v| py::floor_div_int(v, 2).expect("no zero divisor"))
            .map(|v| i32::try_from(v).expect("a half fits"))
            .collect();
        // Sums are int64, mean and true division are float64.
        let mut running = 0_i64;
        let cumsum: Vec<i64> = wide
            .iter()
            .map(|&v| {
                running += v;
                running
            })
            .collect();
        report.add(call.compare_result(Value::map([
            ("add", int32s(&add)),
            ("times_int", int32s(&times_int)),
            ("floor_div", int32s(&floor_div)),
            ("sum", Value::np_i64(wide.iter().sum())),
            ("cumsum", Value::from(cumsum)),
            ("mean", Value::np_f64(np::mean(&floats))),
            (
                "true_div",
                Value::from(floats.iter().map(|&v| v / 2.0).collect::<Vec<f64>>()),
            ),
            (
                "times_float",
                Value::from(floats.iter().map(|&v| v * 2.5).collect::<Vec<f64>>()),
            ),
            (
                "times_int64",
                Value::from(wide.iter().map(|&v| v * 2).collect::<Vec<i64>>()),
            ),
        ])));
        assert!(
            add.iter()
                .zip(&wide)
                .any(|(&sum, &v)| i64::from(sum) != 2 * v),
            "the case has no value that wraps around"
        );
    }
    for call in &Case::load("numeric/numpy_int32_add_int")?.calls {
        let values = call.arg("values")?.as_array()?.to_i32()?;
        let number = call.arg("number")?.as_i64()?;
        // A Python int that is no int32 raises; one that is leaves the array int32.
        let outcome = match i32::try_from(number) {
            Ok(number) => {
                let sums: Vec<i32> = values.iter().map(|&v| v.wrapping_add(number)).collect();
                Ok(int32s(&sums))
            }
            Err(_) => Err(Exception::new(
                "OverflowError",
                format!("Python integer {number} out of bounds for int32"),
            )),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_float32_array_computes_in_the_documented_types() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_float32_types")?.calls {
        let values = call.arg("values")?.as_array()?.to_f32()?;
        // A Python float leaves the array (and a float32 scalar) float32; a float64
        // scalar makes the result float64.
        let narrow: Vec<f32> = values.iter().map(|&v| v * 2.5_f32).collect();
        let wide: Vec<f64> = values.iter().map(|&v| f64::from(v) * 2.5).collect();
        let narrow = Value::from(Array::from_f32(&[narrow.len()], &narrow));
        report.add(call.compare_result(Value::map([
            ("times_float", narrow.clone()),
            ("times_float64", Value::from(wide)),
            ("scalar_times_float", narrow),
        ])));
    }
    report.finish();
    Ok(())
}
