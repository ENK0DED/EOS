//! Replays the golden cases of `akkudoktoreos.utils.gridinterpolator`
//! (`parity/targets/scipypieces.py`), bit for bit.

mod common;

use common::{arrays, layouts_as_recorded, list_of};
use eos_numeric::NdArray;
use eos_parity::{Call, Case, Error, Report, Value};
use eos_scipy::gridinterpolator::{
    GridInterpolatorBackend, GridInterpolatorError, LinearGridInterpolator,
    SwitchableGridInterpolator, load_grid_interpolator,
};

/// Returns the backend Python selects for the value its `backend` callable returns: numpy
/// for `"numpy"`, scipy for every other value.
fn selected(name: &str) -> GridInterpolatorBackend {
    match name.parse() {
        Ok(GridInterpolatorBackend::Numpy) => GridInterpolatorBackend::Numpy,
        _ => GridInterpolatorBackend::Scipy,
    }
}

/// Builds the `LinearGridInterpolator` of a call.
fn linear(call: &Call) -> Result<Result<LinearGridInterpolator, GridInterpolatorError>, Error> {
    let grid = arrays(call, "grid")?;
    let values = call.arg("values")?.to_ndarray_f64()?;
    let fill_value = call.arg("fill_value")?.as_optional_f64()?;
    Ok(LinearGridInterpolator::new(&grid, &values, fill_value))
}

/// Compares the outcome of a call that returns an array, with its exceptions.
fn compare(
    report: &mut Report,
    call: &Call,
    outcome: &Result<NdArray<f64>, GridInterpolatorError>,
) -> Result<(), Error> {
    if let (Some(_), Ok(result)) = (call.sweep(), outcome) {
        assert_eq!(result.len(), call.sweep_count()?, "{}", call.label);
    }
    report.add(call.compare_outcome(outcome.as_ref().map(Value::from).map_err(Clone::clone)));
    Ok(())
}

/// Replays a case of `linear_grid_interpolator`.
fn replay_linear(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let xi = call.arg("xi")?.to_ndarray_f64()?;
        let outcome = linear(call)?.and_then(|interpolator| interpolator.call(&xi));
        compare(&mut report, call, &outcome)?;
    }
    report.finish();
    Ok(())
}

/// Replays a case of `switchable_grid_interpolator`.
fn replay_switchable(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let xi = call.arg("xi")?.to_ndarray_f64()?;
        let backend = selected(call.arg("backend")?.as_str()?);
        let outcome = linear(call)?.and_then(|interpolator| {
            let switchable = SwitchableGridInterpolator::new(interpolator.clone());
            // The properties are those of the table (compared as bits: NaN is a value).
            let bits = |values: &[f64]| values.iter().map(|v| v.to_bits()).collect::<Vec<_>>();
            for axis in 0..2 {
                assert_eq!(
                    bits(switchable.grid()[axis]),
                    bits(interpolator.grid()[axis])
                );
            }
            assert_eq!(switchable.values().shape(), interpolator.values().shape());
            assert_eq!(
                bits(switchable.values().as_slice()),
                bits(interpolator.values().as_slice())
            );
            assert_eq!(
                switchable.fill_value().map(f64::to_bits),
                interpolator.fill_value().map(f64::to_bits)
            );
            switchable.call(backend, &xi)
        });
        compare(&mut report, call, &outcome)?;
    }
    report.finish();
    Ok(())
}

/// Replays a case of `load_grid_interpolator`.
fn replay_load(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let outcome = load_grid_interpolator(call.arg("pickled")?.as_bytes()?).map(|loaded| {
            let [first, second] = loaded.grid();
            let axis = |points: &[f64]| {
                NdArray::from_vec(&[points.len()], points.to_vec()).expect("one dimension")
            };
            let loaded = Value::map([
                ("grid", list_of(&[axis(first), axis(second)])),
                ("values", Value::from(loaded.values())),
                (
                    "fill_value",
                    loaded.fill_value().map_or(Value::Null, Value::from),
                ),
            ]);
            match call.result() {
                Some(recorded) => layouts_as_recorded(loaded, recorded),
                None => loaded,
            }
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

#[test]
fn linear_grid_interpolator_at_points_of_every_kind() -> Result<(), Error> {
    replay_linear("scipy/gridinterpolator/linear_grid_interpolator_points")
}

#[test]
fn linear_grid_interpolator_for_points_of_every_shape() -> Result<(), Error> {
    replay_linear("scipy/gridinterpolator/linear_grid_interpolator_shapes")
}

#[test]
fn linear_grid_interpolator_raises_like_the_reference() -> Result<(), Error> {
    replay_linear("scipy/gridinterpolator/linear_grid_interpolator_errors")
}

#[test]
fn switchable_grid_interpolator_with_both_backends() -> Result<(), Error> {
    replay_switchable("scipy/gridinterpolator/switchable_grid_interpolator_points")
}

#[test]
fn switchable_grid_interpolator_for_points_of_every_shape() -> Result<(), Error> {
    replay_switchable("scipy/gridinterpolator/switchable_grid_interpolator_shapes")
}

/// Replays a case of `switchable_grid_interpolator_table`.
fn replay_table(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let xi = call.arg("xi")?.to_ndarray_f64()?;
        let backend = selected(call.arg("backend")?.as_str()?);
        let outcome = load_grid_interpolator(call.arg("pickled")?.as_bytes()?)
            .and_then(|table| SwitchableGridInterpolator::new(table).call(backend, &xi));
        compare(&mut report, call, &outcome)?;
    }
    report.finish();
    Ok(())
}

#[test]
fn switchable_grid_interpolator_on_the_table_of_the_reference() -> Result<(), Error> {
    replay_table("scipy/gridinterpolator/switchable_grid_interpolator_table")
}

#[test]
fn switchable_grid_interpolator_on_tables_with_fill_values_of_every_kind() -> Result<(), Error> {
    replay_table("scipy/gridinterpolator/switchable_grid_interpolator_table_fills")
}

#[test]
fn load_grid_interpolator_reads_the_table_of_the_reference() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_table")
}

#[test]
fn load_grid_interpolator_reads_other_pickles() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_pickles")
}

#[test]
fn load_grid_interpolator_raises_like_the_reference() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_rejected")
}

#[test]
fn load_grid_interpolator_reads_values_of_every_dtype() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_dtypes")
}

#[test]
fn load_grid_interpolator_reads_fill_values_of_every_kind() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_fills")
}

#[test]
fn load_grid_interpolator_checks_the_states_like_numpy() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_states")
}

#[test]
fn load_grid_interpolator_runs_the_opcodes_like_python() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_opcodes")
}

#[test]
fn load_grid_interpolator_takes_objects_of_every_kind() -> Result<(), Error> {
    replay_load("scipy/gridinterpolator/load_grid_interpolator_kinds")
}

#[test]
fn grid_interpolator_backend_has_two_values() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("scipy/gridinterpolator/grid_interpolator_backend")?.calls {
        let outcome = call
            .arg("name")?
            .as_str()?
            .parse::<GridInterpolatorBackend>()
            .map(|backend| Value::from(backend.to_string()));
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}
