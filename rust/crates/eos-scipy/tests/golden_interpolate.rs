//! Replays the golden cases of scipy's `RegularGridInterpolator`
//! (`parity/targets/scipypieces.py`), bit for bit.

mod common;

use common::arrays;
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Report, Value};
use eos_scipy::interpolate::{RegularGridInterpolator, RegularGridInterpolatorError};

/// Builds the interpolator of a call and evaluates it, like the recorded function.
fn regular_grid_interpolator(
    call: &Call,
) -> Result<Result<NdArray<f64>, RegularGridInterpolatorError>, Error> {
    let points = arrays(call, "points")?;
    let values = call.arg("values")?.to_ndarray_f64()?;
    let fill_value = call.arg("fill_value")?.as_optional_f64()?;
    let xi = call.arg("xi")?.to_ndarray_f64()?;
    assert_eq!(points.len(), 2, "{}: two axes", call.label);
    let interpolator = RegularGridInterpolator::new(
        [points[0].as_slice(), points[1].as_slice()],
        &values,
        fill_value,
    );
    if let Ok(interpolator) = &interpolator {
        check_attributes(interpolator, &points, &values, fill_value, &call.label);
    }
    Ok(interpolator.and_then(|interpolator| interpolator.call(&xi)))
}

/// Checks `grid`, `values` and `fill_value` of an interpolator: scipy keeps each axis
/// ascending and turns the values of a descending axis around.
fn check_attributes(
    interpolator: &RegularGridInterpolator,
    points: &[NdArray<f64>],
    values: &NdArray<f64>,
    fill_value: Option<f64>,
    label: &str,
) {
    let bits = |axis: &[f64]| axis.iter().map(|x| x.to_bits()).collect::<Vec<u64>>();
    let mut turned = [false; 2];
    for axis in 0..2 {
        let given = bits(points[axis].as_slice());
        let kept = bits(interpolator.grid()[axis]);
        let reversed: Vec<u64> = given.iter().rev().copied().collect();
        turned[axis] = kept != given;
        assert!(!turned[axis] || kept == reversed, "{label}: axis {axis}");
    }
    let (rows, columns) = (values.shape()[0], values.shape()[1]);
    assert_eq!(interpolator.values().shape(), values.shape(), "{label}");
    for row in 0..rows {
        for column in 0..columns {
            let from_row = if turned[0] { rows - 1 - row } else { row };
            let from_column = if turned[1] {
                columns - 1 - column
            } else {
                column
            };
            assert_eq!(
                interpolator.values()[[row, column]].to_bits(),
                values[[from_row, from_column]].to_bits(),
                "{label}: value {row}, {column}"
            );
        }
    }
    assert_eq!(
        interpolator.fill_value().map(f64::to_bits),
        fill_value.map(f64::to_bits),
        "{label}"
    );
}

/// Replays a case of calls, with their exceptions.
fn replay(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = regular_grid_interpolator(call)?;
        if let (Some(_), Ok(result)) = (call.sweep(), &outcome) {
            assert_eq!(result.len(), call.sweep_count()?, "{}", call.label);
        }
        report.add(call.compare_outcome(outcome.as_ref().map(Value::from).map_err(Clone::clone)));
    }
    report.finish();
    Ok(())
}

#[test]
fn regular_grid_interpolator_at_points_of_every_kind() -> Result<(), Error> {
    replay("scipy/interpolate/regular_grid_interpolator_points")
}

#[test]
fn regular_grid_interpolator_for_points_of_every_shape() -> Result<(), Error> {
    replay("scipy/interpolate/regular_grid_interpolator_shapes")
}

#[test]
fn regular_grid_interpolator_raises_like_scipy() -> Result<(), Error> {
    replay("scipy/interpolate/regular_grid_interpolator_errors")
}
