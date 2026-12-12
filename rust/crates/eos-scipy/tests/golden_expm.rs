//! Replays the golden cases of `scipy.linalg.expm` (`parity/targets/scipypieces.py`), bit
//! for bit.

mod common;

use common::{arrays, list_of};
use eos_parity::{Case, Error, Report, Value};
use eos_scipy::linalg::{expm, pick_pade_structure};

/// Replays a case of `expm_each`: one matrix per element.
fn replay_each(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let matrices = arrays(call, "matrices")?;
        let results: Vec<_> = matrices[..call.sweep_count()?]
            .iter()
            .map(|matrix| expm(matrix).expect("a square matrix"))
            .collect();
        report.add(call.compare_result(list_of(&results)));
    }
    report.finish();
    Ok(())
}

/// Replays a case of `pick_pade_structure`: one matrix per element.
fn replay_structure(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let matrices = arrays(call, "matrices")?;
        let (mut order, mut squarings) = (Vec::new(), Vec::new());
        for matrix in &matrices[..call.sweep_count()?] {
            let structure = pick_pade_structure(matrix).expect("a square matrix");
            order.push(Value::from(structure.order as i64));
            squarings.push(Value::from(structure.squarings as i64));
        }
        report.add(call.compare_result(Value::map([
            ("order", Value::list(order)),
            ("squarings", Value::list(squarings)),
        ])));
    }
    report.finish();
    Ok(())
}

/// Replays a case of direct calls of `expm`, with its exceptions.
fn replay_calls(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let a = call.arg("A")?.to_ndarray_f64()?;
        report.add(call.compare_outcome(expm(&a).as_ref().map(Value::from).map_err(|e| *e)));
    }
    report.finish();
    Ok(())
}

#[test]
fn expm_of_the_matrices_of_rc2_transition() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_rc2_transition")?;
    replay_structure("scipy/linalg/pick_pade_structure_rc2_transition")
}

#[test]
fn expm_of_the_matrices_of_build_distribution_dynamics() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_build_distribution_dynamics")?;
    replay_structure("scipy/linalg/pick_pade_structure_build_distribution_dynamics")
}

#[test]
fn expm_of_the_matrices_of_step_distribution() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_step_distribution")?;
    replay_structure("scipy/linalg/pick_pade_structure_step_distribution")
}

#[test]
fn expm_of_dense_matrices_of_every_order() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_dense")?;
    replay_structure("scipy/linalg/pick_pade_structure_dense")
}

#[test]
fn expm_of_matrices_whose_order_the_backward_error_decides() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_backward_error")?;
    replay_structure("scipy/linalg/pick_pade_structure_backward_error")
}

#[test]
fn expm_of_triangular_matrices() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_triangular")?;
    replay_structure("scipy/linalg/pick_pade_structure_triangular")
}

#[test]
fn expm_of_diagonal_matrices() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_diagonal")
}

#[test]
fn expm_at_the_ends_of_the_range() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_extreme")
}

#[test]
fn expm_of_nan_and_infinity() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_nonfinite")
}

#[test]
fn expm_of_other_shapes() -> Result<(), Error> {
    replay_calls("scipy/linalg/expm_shapes")
}

#[test]
fn expm_raises_like_scipy() -> Result<(), Error> {
    replay_calls("scipy/linalg/expm_errors")
}

/// The second pivot of the Padé denominator is exactly zero, which scipy does not report.
#[test]
fn expm_of_matrices_with_a_zero_pivot() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_singular")?;
    replay_structure("scipy/linalg/pick_pade_structure_singular")
}

/// A ratio of norms equal to the largest one of an order takes the next order.
#[test]
fn expm_of_matrices_on_the_thresholds_of_the_orders() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_thresholds")?;
    replay_structure("scipy/linalg/pick_pade_structure_thresholds")?;
    let case = Case::load("scipy/linalg/pick_pade_structure_thresholds")?;
    let matrices = arrays(&case.calls[0], "matrices")?;
    let structures: Vec<_> = matrices
        .iter()
        .map(|matrix| {
            let structure = pick_pade_structure(matrix).expect("a square matrix");
            (structure.order, structure.squarings)
        })
        .collect();
    assert_eq!(structures, [(5, 0), (7, 0), (9, 0), (13, 0)]);
    Ok(())
}

/// The matrix of 12 rows whose exponential scipy changes with the number of threads.
#[test]
fn expm_of_the_step_that_threads_change() -> Result<(), Error> {
    replay_each("scipy/linalg/expm_each_one_thread")?;
    let case = Case::load("scipy/linalg/expm_each_one_thread")?;
    let matrix = &arrays(&case.calls[0], "matrices")?[0];
    let result = expm(matrix).expect("a square matrix");
    assert_eq!(result[[9, 0]].to_bits(), 0x400d_2bb6_4870_99af);
    Ok(())
}
