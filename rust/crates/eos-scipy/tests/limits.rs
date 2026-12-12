//! The limits of the port: what scipy computes and the port refuses with a typed error
//! (class name `NotImplementedError`, "Not ported: ... scipy computes there."), as
//! `rust/PORTING.md` lists it. No golden case can hold these, because the reference
//! returns a result there. No public function panics for a limit.

use eos_numeric::{NdArray, PyException};
use eos_scipy::interpolate::RegularGridInterpolator;
use eos_scipy::linalg::{expm, pick_pade_structure, svd};
use eos_scipy::openblas::{dgemm, dgemv_n, dgetrf, dgetrs_transposed};
use eos_scipy::optimize::{MAX_PARAMETERS, Options, PerParameter, least_squares};

/// The error of a residual function that never fails.
#[derive(Debug)]
enum Never {}

impl std::fmt::Display for Never {
    fn fmt(&self, _: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match *self {}
    }
}

impl PyException for Never {
    fn class_name(&self) -> &'static str {
        match *self {}
    }
}

/// Returns a matrix without equal elements.
fn matrix(rows: usize, columns: usize) -> NdArray<f64> {
    let mut a = NdArray::filled(&[rows, columns], 0.0);
    for row in 0..rows {
        for column in 0..columns {
            let position = u32::try_from(row * columns + column).expect("a small matrix");
            a[[row, column]] = 1.0 / (1.0 + f64::from(position));
        }
    }
    a
}

/// Returns bounds on every parameter.
fn bounded() -> Options {
    Options {
        lower: PerParameter::Scalar(-10.0),
        upper: PerParameter::Scalar(10.0),
        ..Options::default()
    }
}

/// Returns the class name and the message of an error.
fn raised<E: PyException>(error: &E) -> (&'static str, String) {
    (error.class_name(), error.to_string())
}

/// Returns what the port raises for a limit: `NotImplementedError` with this message.
fn not_ported(message: &str) -> (&'static str, String) {
    ("NotImplementedError", message.to_owned())
}

/// Returns the identity with a one next to its first element: in row 1 of column 0 for
/// the BLAS routines, in row 0 of column 1 as an array in C order.
fn identity_with_a_one(n: usize) -> Vec<f64> {
    let mut a = vec![0.0; n * n];
    for index in 0..n {
        a[index * n + index] = 1.0;
    }
    a[1] = 1.0;
    a
}

#[test]
fn svd_of_25_columns_is_the_largest() {
    assert!(svd(&matrix(30, 25)).is_ok());
}

#[test]
fn svd_of_26_columns_is_refused() {
    let error = svd(&NdArray::filled(&[30, 26], 1.0)).expect_err("26 columns");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: svd of 30 rows and 26 columns, more than 25 columns (divide and \
             conquer). scipy computes there."
        )
    );
}

#[test]
fn svd_of_more_columns_than_rows_is_refused() {
    let error = svd(&NdArray::filled(&[3, 4], 1.0)).expect_err("3 x 4");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: svd of 3 rows and 4 columns, more columns than rows. scipy computes \
             there."
        )
    );
}

#[test]
fn svd_of_three_dimensions_is_refused() {
    let error = svd(&NdArray::filled(&[2, 3, 3], 1.0)).expect_err("a stack");
    assert_eq!(
        raised(&error),
        not_ported("Not ported: svd of a stack of matrices. scipy computes there.")
    );
    // scipy looks for NaN first, and so does the port.
    let error = svd(&NdArray::filled(&[2, 3, 3], f64::NAN)).expect_err("NaN");
    assert_eq!(error.class_name(), "ValueError");
}

#[test]
fn svd_of_a_stack_without_matrices_raises_like_scipy() {
    // scipy's `_apply_over_batch` raises before it would decompose anything; a stack of
    // empty matrices is a stack that holds matrices.
    for shape in [&[0, 2, 2][..], &[3, 0, 2, 2], &[0, 0, 0]] {
        let error = svd(&NdArray::filled(shape, 1.0)).expect_err("no matrices");
        assert_eq!(
            raised(&error),
            (
                "ValueError",
                "`svd` does not support zero-size batches.".to_owned()
            ),
            "{shape:?}"
        );
    }
    let error = svd(&NdArray::filled(&[2, 0, 2], 1.0)).expect_err("a stack");
    assert_eq!(error.class_name(), "NotImplementedError");
}

#[test]
fn expm_of_32_rows_is_the_largest() {
    assert!(expm(&matrix(32, 32)).is_ok());
}

#[test]
fn expm_of_33_rows_is_refused_unless_diagonal() {
    let a = NdArray::from_vec(&[33, 33], identity_with_a_one(33)).expect("33 x 33");
    let message = "Not ported: expm of a matrix of 33 rows, more than 32 (OpenBLAS computes it \
                   in blocks). scipy computes there.";
    assert_eq!(raised(&expm(&a).expect_err("33 rows")), not_ported(message));
    assert_eq!(
        raised(&pick_pade_structure(&a).expect_err("33 rows")),
        not_ported(message)
    );
    // One matrix of a stack that is not diagonal is enough.
    let mut stack = vec![0.0; 33 * 33];
    stack.extend(identity_with_a_one(33));
    let stack = NdArray::from_vec(&[2, 33, 33], stack).expect("2 x 33 x 33");
    assert_eq!(
        raised(&expm(&stack).expect_err("33 rows")),
        not_ported(message)
    );
    // A diagonal matrix needs no BLAS.
    let mut diagonal = NdArray::filled(&[33, 33], 0.0);
    for index in 0..33 {
        diagonal[[index, index]] = 1.0;
    }
    let result = expm(&diagonal).expect("a diagonal matrix");
    assert_eq!(result[[32, 32]], 1.0_f64.exp());
    assert_eq!(result[[0, 1]], 0.0);
}

#[test]
fn pick_pade_structure_of_other_shapes_is_refused() {
    let message = "Not ported: pick_pade_structure of anything but one square matrix of 2 rows \
                   or more. scipy's expm does not ask for it there.";
    for shape in [&[1, 1][..], &[2, 3], &[4], &[2, 2, 2], &[0, 0]] {
        let error = pick_pade_structure(&NdArray::filled(shape, 1.0)).expect_err("the shape");
        assert_eq!(raised(&error), not_ported(message), "{shape:?}");
    }
}

#[test]
fn dgemv_of_2048_rows_and_more_is_computed() {
    // scipy: 2048 x 1 ones times [1] gives 2048 ones. The golden case
    // `scipy/openblas/dgemv` has matrices up to 4100 rows.
    let a = vec![1.0; 2048];
    let mut y = vec![0.0; 2048];
    dgemv_n(2048, 1, 1.0, &a, 2048, &[1.0], false, &mut y);
    assert_eq!(y, vec![1.0; 2048]);
}

#[test]
fn dgemm_of_33_columns_is_refused() {
    let a = vec![1.0; 33];
    let mut c = vec![0.0; 33];
    // 1 x 33 times 33 x 1, and 1 x 1 times 1 x 33.
    let error = dgemm(1, 1, 33, 1.0, &a, 1, &a, 33, 0.0, &mut c, 1).expect_err("k of 33");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: dgemm of 1 x 33 times 33 x 1, more than 32 columns (OpenBLAS adds in \
             blocks). scipy computes there."
        )
    );
    let error = dgemm(1, 33, 1, 1.0, &a, 1, &a, 1, 0.0, &mut c, 1).expect_err("n of 33");
    assert_eq!(error.class_name(), "NotImplementedError");
    assert_eq!(c, vec![0.0; 33], "nothing was written");
    assert!(dgemm(33, 1, 1, 1.0, &a, 33, &a, 1, 0.0, &mut c, 33).is_ok());
    assert_eq!(c, vec![1.0; 33]);
}

#[test]
fn dgetrf_of_33_columns_is_refused() {
    let mut a = identity_with_a_one(33);
    let before = a.clone();
    let mut ipiv = vec![0; 33];
    let error = dgetrf(33, &mut a, 33, &mut ipiv).expect_err("33 columns");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: dgetrf of 33 columns, more than 32 (OpenBLAS factors recursively \
             from 34 columns on). \
             scipy computes there."
        )
    );
    assert_eq!(a, before, "nothing was written");
    let mut a = identity_with_a_one(32);
    let mut ipiv = vec![0; 32];
    assert_eq!(dgetrf(32, &mut a, 32, &mut ipiv), Ok(0));
}

#[test]
fn dgetrs_of_33_rows_or_one_right_hand_side_is_refused() {
    let a = identity_with_a_one(33);
    let ipiv: Vec<usize> = (1..=33).collect();
    let mut b = vec![1.0; 66];
    let error = dgetrs_transposed(33, 2, &a, 33, &ipiv, &mut b, 33).expect_err("33 rows");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: dgetrs of 33 rows, more than 32 (OpenBLAS solves in blocks). scipy \
             computes there."
        )
    );
    let a = identity_with_a_one(3);
    let error = dgetrs_transposed(3, 1, &a, 3, &ipiv[..3], &mut b[..3], 3).expect_err("one");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: dgetrs of one right hand side (OpenBLAS solves it with dtrsv). scipy \
             computes there."
        )
    );
    assert_eq!(b, vec![1.0; 66], "nothing was written");
    // Two right hand sides of ones: A^T x = b, where A is the identity with a one in
    // row 1 of column 0, so x1 = 1 and x0 = 1 - x1 = 0.
    assert!(dgetrs_transposed(3, 2, &a, 3, &ipiv[..3], &mut b[..6], 3).is_ok());
    assert_eq!(b[..6], [0.0, 1.0, 1.0, 0.0, 1.0, 1.0]);
    // Without a right hand side nothing is done.
    assert!(dgetrs_transposed(3, 0, &a, 3, &ipiv[..3], &mut [], 3).is_ok());
}

/// The matrix of the review: scipy's `dgetrf` returns the pivot rows 1, 1, 2 (from 0)
/// and `info = 0`. The golden case `scipy/openblas/dgetrf` holds it with its factors.
#[test]
fn dgetrf_takes_the_pivots_of_openblas_for_nan() {
    // [[1, 0, 0], [NaN, 1, 0], [3, 0, 1]] by columns.
    let mut a = vec![1.0, f64::NAN, 3.0, 0.0, 1.0, 0.0, 0.0, 0.0, 1.0];
    let mut ipiv = vec![0; 3];
    assert_eq!(dgetrf(3, &mut a, 3, &mut ipiv), Ok(0));
    assert_eq!(ipiv, [2, 2, 3]);
    // The example of the documentation of `dgetrf`: the pivots of an aligned start, also
    // for a slice that starts 8 bytes later.
    let mut a = vec![0.0; 82];
    for (row, value) in [2.0, 3.0, 2.0, 4.0, 4.0, 2.0, 4.0, f64::NAN, 2.0]
        .into_iter()
        .enumerate()
    {
        a[1 + row] = value;
    }
    for column in 1..9 {
        a[1 + 10 * column] = 1.0;
    }
    let mut ipiv = vec![0; 9];
    assert_eq!(dgetrf(9, &mut a[1..], 9, &mut ipiv), Ok(0));
    assert_eq!(ipiv, [4, 2, 3, 5, 7, 6, 7, 8, 9]);
}

#[test]
fn regular_grid_interpolator_of_other_grids_is_refused() {
    let values = NdArray::filled(&[2, 2, 3], 1.0);
    let error = RegularGridInterpolator::new([&[0.0, 1.0], &[0.0, 1.0]], &values, None)
        .expect_err("three dimensions");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: RegularGridInterpolator of values of 3 dimensions, more than 2. scipy \
             computes there."
        )
    );
    let values = NdArray::filled(&[2, 0], 1.0);
    let error = RegularGridInterpolator::new([&[0.0, 1.0], &[]], &values, None)
        .expect_err("an axis without points");
    assert_eq!(
        raised(&error),
        not_ported(
            "Not ported: RegularGridInterpolator of an axis without points (dimension 1). \
             scipy reads outside of its arrays there."
        )
    );
    // scipy's own checks come first.
    let error = RegularGridInterpolator::new([&[0.0, 1.0], &[]], &values.clone(), Some(0.0))
        .and(RegularGridInterpolator::new(
            [&[1.0, 1.0], &[]],
            &values,
            None,
        ))
        .expect_err("an axis that does not ascend");
    assert_eq!(error.class_name(), "NotImplementedError");
    let error = RegularGridInterpolator::new([&[1.0, 1.0], &[]], &values, None)
        .expect_err("an axis that does not ascend");
    assert_eq!(error.class_name(), "ValueError");
}

#[test]
fn least_squares_of_25_parameters_is_the_largest() {
    let fit = least_squares(
        |x: &[f64]| Ok::<_, Never>(x.iter().map(|value| value - 0.5).collect()),
        &[0.0; MAX_PARAMETERS],
        &bounded(),
    );
    assert!(fit.is_ok_and(|fit| fit.success));
}

/// Returns the class name and the message of the error of a fit that must fail.
fn refused(x0: &[f64], options: &Options) -> (&'static str, String) {
    let mut calls = 0;
    let fit = least_squares(
        |x: &[f64]| {
            calls += 1;
            Ok::<_, Never>(x.to_vec())
        },
        x0,
        options,
    );
    let error = fit.expect_err("the port refuses this problem");
    assert_eq!(calls, 0, "refused before the residuals are evaluated");
    (error.class_name(), error.to_string())
}

#[test]
fn least_squares_of_26_parameters_is_refused() {
    assert_eq!(
        refused(&[0.0; MAX_PARAMETERS + 1], &bounded()),
        (
            "NotImplementedError",
            "Not ported: least_squares of 26 parameters, more than 25 (the singular value \
             decomposition by divide and conquer). scipy computes there."
                .to_owned()
        )
    );
}

#[test]
fn least_squares_without_parameters_is_refused() {
    assert_eq!(
        refused(&[], &bounded()),
        (
            "NotImplementedError",
            "Not ported: least_squares without parameters (trf_no_bounds). scipy computes \
             there."
                .to_owned()
        )
    );
}

#[test]
fn least_squares_without_bounds_is_refused() {
    let message = "Not ported: least_squares without any finite bound (trf_no_bounds). scipy \
                   computes there.";
    assert_eq!(
        refused(&[1.0, 2.0], &Options::default()),
        ("NotImplementedError", message.to_owned())
    );
    // An argument that scipy rejects is rejected first, with the exception of scipy.
    let invalid = Options {
        ftol: Some(-1.0),
        xtol: Some(-1.0),
        gtol: Some(-1.0),
        ..Options::default()
    };
    assert_eq!(refused(&[1.0, 2.0], &invalid).0, "ValueError");
    assert_eq!(
        refused(&[0.0; MAX_PARAMETERS + 1], &invalid).0,
        "ValueError"
    );
    assert_eq!(refused(&[], &invalid).0, "ValueError");
}

/// scipy raises here, and so does the port (the golden case
/// `scipy/optimize/least_squares_residual_counts` holds more patterns): one, two and
/// three residuals for the start and the two columns of the first Jacobian.
#[test]
fn least_squares_with_a_growing_number_of_residuals_raises_like_scipy() {
    let mut calls = 0;
    let fit = least_squares(
        |x: &[f64]| {
            calls += 1;
            Ok::<_, Never>(vec![x[0]; calls])
        },
        &[1.0, 2.0],
        &bounded(),
    );
    let error = fit.expect_err("numpy cannot store two residuals in one");
    assert_eq!(calls, 3);
    assert_eq!(error.class_name(), "ValueError");
    assert_eq!(
        error.to_string(),
        "could not broadcast input array from shape (2,) into shape (1,)"
    );
}
