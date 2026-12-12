//! Replays the golden cases of the numpy functions (outside compiled code).

use eos_numeric::npsort;
use eos_numeric::{NdArray, np, py};
use eos_parity::{Array, Call, Case, DType, Error, Exception, Layout, Report, Value};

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
        let (xp, fp) = (call.arg("xp")?.to_f64s()?, call.arg("fp")?.to_f64s()?);
        let x = call.arg("x")?.to_f64s()?;
        report
            .add(call.compare_result(np::interp_array(&x, &xp, &fp).expect("points with values")));
        // For increasing points the search does not depend on the value before.
        let single: Vec<f64> = x
            .iter()
            .map(|&x| np::try_interp(x, &xp, &fp).expect("points with values"))
            .collect();
        report.add(call.compare_result(single));
        // The form for increasing points, which the pvlib port calls.
        let increasing: Vec<f64> = x.into_iter().map(|x| np::interp(x, &xp, &fp)).collect();
        report.add(call.compare_result(increasing));
    }
    report.finish();
    Ok(())
}

/// Points numpy does not check (unsorted, repeated, NaN, infinite): the result is that of
/// numpy's interval search, which starts at the interval of the value before.
#[test]
fn interp_of_any_points_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_interp_any_points")?.calls {
        let (xp, fp) = (call.arg("xp")?.to_f64s()?, call.arg("fp")?.to_f64s()?);
        let x = call.arg("x")?.to_f64s()?;
        report
            .add(call.compare_result(np::interp_array(&x, &xp, &fp).expect("points with values")));
    }
    report.finish();
    Ok(())
}

/// numpy 2.4.6: `np.interp(0.5, [], [])` raises `ValueError("array of sample points is
/// empty")`, `np.interp(0.5, [0.0], [])` and `np.interp(0.5, [0.0, 1.0], [1.0])` raise
/// `ValueError("fp and xp are not of the same length.")`.
#[test]
fn interp_without_points_is_the_error_of_numpy() {
    let empty = np::interp_array(&[0.5], &[], &[]).unwrap_err();
    assert_eq!(empty.to_string(), "array of sample points is empty");
    for (xp, fp) in [(&[0.0][..], &[][..]), (&[0.0, 1.0][..], &[1.0][..])] {
        let lengths = np::try_interp(0.5, xp, fp).unwrap_err();
        assert_eq!(lengths.to_string(), "fp and xp are not of the same length.");
    }
    assert_eq!(np::interp_array(&[], &[], &[]), Err(np::InterpError::Empty));
    // No points and one value: numpy looks at the points first (measured:
    // `np.interp(0.5, [], [1.0])` raises "array of sample points is empty").
    assert_eq!(
        np::try_interp(0.5, &[], &[1.0]),
        Err(np::InterpError::Empty)
    );
    assert_eq!(
        np::interp_array(&[0.5], &[], &[1.0]),
        Err(np::InterpError::Empty)
    );
}

/// numpy has no array of more than 64 dimensions and refuses the shape before it looks
/// at a length.
#[test]
fn an_array_has_at_most_64_dimensions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_zeros_rank")?.calls {
        let rank = call.arg("rank")?.as_usize()?;
        let mut dimensions = vec![1_i128; rank];
        dimensions[0] = i128::from(call.arg("first")?.as_i64()?);
        match NdArray::try_filled_signed(&dimensions, 0.0) {
            Ok(array) => {
                let elements = i64::try_from(array.len()).expect("a few elements");
                report.add(call.compare_result(elements));
            }
            Err(error) => {
                report.add(call.compare_raised(&error));
            }
        }
        // The array of that shape over given elements: as numpy holds it or not at all.
        if let Ok(shape) = dimensions
            .iter()
            .map(|&length| usize::try_from(length))
            .collect::<Result<Vec<_>, _>>()
        {
            let elements = usize::from(!shape.contains(&0));
            let held = NdArray::from_vec(&shape, vec![0.0; elements]);
            assert_eq!(held.is_ok(), rank <= 64, "{}", call.place());
        }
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

/// Returns the elements of a float32, int64 or uint64 array as numpy converts them to
/// float64.
fn converted(array: &Array) -> Result<Vec<f64>, Error> {
    match array.dtype() {
        DType::F32 => Ok(array.to_f32()?.into_iter().map(f64::from).collect()),
        #[allow(clippy::cast_precision_loss)]
        DType::I64 => Ok(array.to_i64()?.into_iter().map(|v| v as f64).collect()),
        #[allow(clippy::cast_precision_loss)]
        DType::U64 => Ok(array.to_u64()?.into_iter().map(|v| v as f64).collect()),
        other => Err(Error::Value(format!(
            "no conversion of {} to float64",
            other.code()
        ))),
    }
}

#[test]
fn a_sum_that_converts_its_input_adds_chunk_by_chunk() -> Result<(), Error> {
    let mut report = Report::new();
    let mut shows = 0;
    for call in &Case::load("numeric/numpy_sum_converted")?.calls {
        let values = converted(call.arg("values")?.as_array()?)?;
        let sum = np::sum_converted(&values);
        // The sum in one piece is another one for most arrays of more than one chunk.
        shows += usize::from(sum.to_bits() != np::sum(&values).to_bits());
        report.add(call.compare_result(sum));
    }
    for call in &Case::load("numeric/numpy_mean_converted")?.calls {
        let values = converted(call.arg("values")?.as_array()?)?;
        let mean = np::mean_converted(&values);
        shows += usize::from(mean.to_bits() != np::mean(&values).to_bits());
        report.add(call.compare_result(mean));
    }
    report.finish();
    assert!(shows >= 12, "only {shows} calls tell the two sums apart");
    Ok(())
}

#[test]
fn sums_along_an_axis_that_convert_their_input_are_those_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let mut shows = 0;
    for call in &Case::load("numeric/numpy_sum_axis_converted")?.calls {
        let array = call.arg("values")?.as_array()?;
        let values = NdArray::from_vec(array.shape(), converted(array)?).expect("the shape");
        let axis = call.arg("axis")?;
        let (actual, whole) = if axis.is_null() {
            (
                Array::from_f64(&[], &[np::sum_converted(values.as_slice())]),
                Array::from_f64(&[], &[np::sum(values.as_slice())]),
            )
        } else {
            let (actual, whole) = match axis.as_i64()? {
                0 => (np::sum_axis0_converted(&values), np::sum_axis0(&values)),
                _ => (np::sum_axis1_converted(&values), np::sum_axis1(&values)),
            };
            (
                Array::from_f64(&[actual.len()], &actual),
                Array::from_f64(&[whole.len()], &whole),
            )
        };
        shows += usize::from(actual != whole);
        report.add(call.compare_result(actual));
    }
    report.finish();
    assert!(shows >= 7, "only {shows} calls tell the sums apart");
    Ok(())
}

#[test]
fn a_sum_without_an_axis_follows_the_layout_of_the_array() -> Result<(), Error> {
    let mut report = Report::new();
    let (mut gapped, mut shows, mut empty) = (0, 0, 0);
    for call in &Case::load("numeric/numpy_sum_converted_nd")?.calls {
        let array = call.arg("values")?.as_array()?;
        gapped += usize::from(matches!(array.layout(), Layout::Strided(_)));
        empty += usize::from(array.is_empty());
        // The elements in the order of the index, and the strides numpy had for them.
        let elements = converted(&array.in_c_order())?;
        let values = NdArray::from_vec(array.shape(), elements).expect("the shape");
        let strides = array.strides();
        let sum = np::sum_converted_nd(&values, &strides);
        let mean = np::mean_converted_nd(&values, &strides);
        shows += usize::from(sum.to_bits() != np::sum_converted(values.as_slice()).to_bits());
        report.add(call.compare_result(Value::map([("sum", sum), ("mean", mean)])));
    }
    for call in &Case::load("numeric/numpy_sum_nd")?.calls {
        let array = call.arg("values")?.as_array()?;
        gapped += usize::from(matches!(array.layout(), Layout::Strided(_)));
        empty += usize::from(array.is_empty());
        let values = array.in_c_order().to_ndarray_f64()?;
        let strides = array.strides();
        let sum = np::sum_nd(&values, &strides);
        let mean = np::mean_nd(&values, &strides);
        shows += usize::from(sum.to_bits() != np::sum(values.as_slice()).to_bits());
        report.add(call.compare_result(Value::map([("sum", sum), ("mean", mean)])));
    }
    report.finish();
    assert!(gapped >= 27, "only {gapped} arrays are views with gaps");
    // The sum of nothing is +0.0 and its mean is NaN, on both paths.
    assert!(empty >= 6, "only {empty} arrays have no elements");
    assert!(
        shows >= 25,
        "only {shows} calls differ from the sum of the copy"
    );
    Ok(())
}

#[test]
fn linspace_with_arrays_as_ends_is_that_of_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let (mut shows, mut broadcast, mut refused) = (0, 0, 0);
    for call in &Case::load("numeric/numpy_linspace_arrays")?.calls {
        let (start, stop) = (floats(call, "start")?, floats(call, "stop")?);
        let num = call.arg("num")?.as_usize()?;
        if call.raised().is_some() {
            // Ends that numpy cannot broadcast: the port panics with numpy's message, the
            // shape of the stop first and a space at the end.
            let panic = std::panic::catch_unwind(|| np::linspace_arrays(&start, &stop, num))
                .expect_err("ends of lengths that differ cannot be broadcast");
            let message = panic.downcast_ref::<String>().cloned().unwrap_or_default();
            let raised: Result<Value, Exception> = Err(Exception::new("ValueError", message));
            report.add(call.compare_outcome(raised));
            refused += 1;
            continue;
        }
        let actual = np::linspace_arrays(&start, &stop, num);
        // A column on its own is np.linspace of its ends, unless another column has a
        // step of 0. An end of one element is the end of every column.
        let columns = actual.shape()[1];
        broadcast += usize::from(start.len() != stop.len());
        let end = |ends: &[f64], column: usize| ends[if ends.len() == 1 { 0 } else { column }];
        shows += usize::from((0..columns).any(|column| {
            let alone = np::linspace(end(&start, column), end(&stop, column), num);
            (0..num).any(|index| actual[[index, column]].to_bits() != alone[index].to_bits())
        }));
        report.add(call.compare_result(&actual));
    }
    report.finish();
    assert!(shows >= 4, "only {shows} calls show the shared step rule");
    assert!(broadcast >= 4, "only {broadcast} calls broadcast an end");
    assert!(
        refused >= 2,
        "only {refused} calls have ends that numpy refuses"
    );
    Ok(())
}

#[test]
fn the_loop_of_power_and_clip_follows_the_shape_of_the_scalar_operand() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_power_broadcast")?.calls {
        let x = floats(call, "x")?;
        let count = call.sweep_count()?;
        let own: Vec<f64> = (0..count).map(|i| np::power(x[i], 2.0)).collect();
        let pow: Vec<f64> = (0..count).map(|i| py::pow(x[i], 2.0)).collect();
        assert!(
            own.iter().zip(&pow).all(|(own, pow)| own != pow),
            "{}: every value tells the loops apart",
            call.place()
        );
        report.add(call.compare_result(Value::map([
            ("one_element_exponent", own.clone()),
            ("zero_dimension_exponent", own.clone()),
            ("broadcast_view_exponent", own.clone()),
            ("zero_dimension_base", own),
            ("full_exponent", pow.clone()),
            ("one_element_each", pow.clone()),
            ("base_broadcast", pow),
        ])));
    }
    let mut shows = 0;
    for call in &Case::load("numeric/numpy_clip_broadcast")?.calls {
        let (low, high) = (call.arg("low")?.as_f64()?, call.arg("high")?.as_f64()?);
        let x = floats(call, "x")?;
        let constant: Vec<f64> = x.iter().map(|&x| np::clip(x, low, high)).collect();
        let arrays: Vec<f64> = x.iter().map(|&x| np::clip_arrays(x, low, high)).collect();
        shows += usize::from(
            constant
                .iter()
                .zip(&arrays)
                .any(|(constant, arrays)| constant.to_bits() != arrays.to_bits()),
        );
        report.add(call.compare_result(Value::map([
            ("one_element_bounds", constant.clone()),
            ("zero_dimension_bounds", constant.clone()),
            ("numpy_scalar_bounds", constant.clone()),
            ("scalar_x", constant),
            ("full_bounds", arrays.clone()),
            ("scalar_low_full_high", arrays.clone()),
            ("full_low_scalar_high", arrays.clone()),
            ("one_element_each", arrays),
        ])));
    }
    report.finish();
    assert!(shows >= 3, "only {shows} calls tell the loops apart");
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

#[test]
fn the_default_argsort_leaves_equal_values_where_numpy_does() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_argsort")?.calls {
        let order = match call.arg("dtype")?.as_str()? {
            "int64" => npsort::argsort_i64(&call.arg("values")?.to_i64s()?)
                .expect("numpy returned no padding position"),
            "float64" => {
                // The random draws are int64 arrays, converted to float64 by the call.
                let values = floats(call, "values").or_else(|_| {
                    call.arg("values")?
                        .to_i64s()
                        .map(|v| v.into_iter().map(|x| x as f64).collect())
                })?;
                npsort::argsort_f64(&values).expect("numpy returned no padding position")
            }
            "str" => {
                let texts: Vec<String> = call
                    .arg("values")?
                    .to_i64s()?
                    .iter()
                    .map(|v| format!("k{v:08}"))
                    .collect();
                npsort::argsort_by(texts.len(), true, |a, b| texts[a] < texts[b])
            }
            "bool" => {
                let flags: Vec<bool> = call
                    .arg("values")?
                    .to_i64s()?
                    .iter()
                    .map(|&v| v != 0)
                    .collect();
                npsort::argsort_by(flags.len(), false, |a, b| !flags[a] && flags[b])
            }
            "datetime64[ns]" => {
                let counts = call.arg("values")?.to_i64s()?;
                npsort::argsort_by(counts.len(), false, |a, b| counts[a] < counts[b])
            }
            other => panic!("no argsort for {other}"),
        };
        report.add(call.compare_result(indexes(order)));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_partition_with_several_kth_moves_the_values_like_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_partition")?.calls {
        let mut values = floats(call, "values")?;
        let kth: Vec<isize> = call
            .arg("kth")?
            .as_list()?
            .iter()
            .map(|k| k.as_i64().map(|k| isize::try_from(k).expect("a kth fits")))
            .collect::<Result<_, _>>()?;
        let outcome = match np::partition(&mut values, &kth) {
            Ok(()) => Ok(Value::from(values.as_slice())),
            Err(error @ np::PartitionError::OutOfBounds { .. }) => {
                Err(Exception::new("ValueError", error.to_string()))
            }
            Err(np::PartitionError::OneKth) => panic!("the case has two or more kth"),
        };
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn add_reduceat_starts_each_segment_with_its_first_value_like_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_add_reduceat")?.calls {
        let values = floats(call, "values")?;
        let indices: Vec<isize> = call
            .arg("indices")?
            .as_list()?
            .iter()
            .map(|k| {
                k.as_i64()
                    .map(|k| isize::try_from(k).expect("an index fits"))
            })
            .collect::<Result<_, _>>()?;
        let outcome = np::add_reduceat(&values, &indices)
            .map(Value::from)
            .map_err(|error| Exception::new("IndexError", error.to_string()));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn a_reduction_along_an_axis_follows_the_layout_like_numpy() -> Result<(), Error> {
    let mut report = Report::new();
    let mut layout_shows = 0;
    for call in &Case::load("numeric/numpy_reduce_axis")?.calls {
        let array = call.arg("values")?.as_array()?;
        let values = array.in_c_order().to_ndarray_f64()?;
        let strides = array.strides();
        let axis = usize::try_from(call.arg("axis")?.as_i64()?).unwrap_or(usize::MAX);
        let ufunc = match call.arg("ufunc")?.as_str()? {
            "add" => np::AxisUfunc::Add,
            "maximum" => np::AxisUfunc::Maximum,
            "minimum" => np::AxisUfunc::Minimum,
            "fmax" => np::AxisUfunc::Fmax,
            _ => np::AxisUfunc::Fmin,
        };
        let outcome = np::reduce_axis(&values, &strides, axis, ufunc);
        if let (Ok(result), &[rows, columns]) = (&outcome, values.shape())
            && rows > 0
            && columns > 0
        {
            let c_strides = [isize::try_from(columns * 8).unwrap_or(0), 8];
            let copy = np::reduce_axis(&values, &c_strides, axis, ufunc);
            let differs = copy.map(|copy| {
                copy.iter()
                    .zip(result)
                    .any(|(a, b)| a.to_bits() != b.to_bits())
            });
            layout_shows += usize::from(differs.unwrap_or(false));
        }
        let outcome = outcome
            .map(Value::from)
            .map_err(|error| Exception::new("ValueError", error.to_string()));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    assert!(
        layout_shows >= 20,
        "only {layout_shows} calls differ from the C copy"
    );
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
fn a_uint8_array_sums_in_uint64() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("numeric/numpy_uint8_types")?.calls {
        let array = call.arg("values")?.as_array()?;
        let values = array.to_ndarray_u8()?;
        let (rows, columns) = (values.shape()[0], values.shape()[1]);
        let wide: Vec<u64> = values.as_slice().iter().map(|&v| u64::from(v)).collect();
        let floats: Vec<f64> = values.as_slice().iter().map(|&v| f64::from(v)).collect();
        let row_sums: Vec<u64> = wide
            .chunks_exact(columns)
            .map(|row| row.iter().sum())
            .collect();
        let mut running = 0_u64;
        let cumsum: Vec<u64> = wide
            .iter()
            .map(|&v| {
                running += v;
                running
            })
            .collect();
        // With itself and with a Python int the array stays uint8 and wraps around.
        let add: Vec<u8> = values
            .as_slice()
            .iter()
            .map(|&v| v.wrapping_add(v))
            .collect();
        let times_int: Vec<u8> = values
            .as_slice()
            .iter()
            .map(|&v| v.wrapping_mul(2))
            .collect();
        report.add(call.compare_result(Value::map([
            ("sum", Value::np_u64(wide.iter().sum())),
            (
                "sum_axis1",
                Value::from(Array::from_u64(&[rows], &row_sums)),
            ),
            (
                "cumsum",
                Value::from(Array::from_u64(&[cumsum.len()], &cumsum)),
            ),
            // The values are whole and their sum is exact: the order does not show.
            ("mean", Value::np_f64(np::mean_converted(&floats))),
            ("add", Value::from(Array::from_u8(&[rows, columns], &add))),
            (
                "times_int",
                Value::from(Array::from_u8(&[rows, columns], &times_int)),
            ),
        ])));
        assert!(
            add.iter()
                .zip(&wide)
                .any(|(&sum, &v)| u64::from(sum) != 2 * v),
            "the case has no value that wraps around"
        );
        assert!(wide.iter().sum::<u64>() > 255, "the sum fits uint8");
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
