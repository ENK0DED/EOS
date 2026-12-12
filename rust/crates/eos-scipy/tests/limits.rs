//! The limits of the port: what scipy computes and the port refuses by a panic, as
//! `rust/PORTING.md` lists it. No golden case can hold these, because the reference
//! returns a result there.

use eos_numeric::{NdArray, PyException};
use eos_scipy::linalg::{expm, svd};
use eos_scipy::openblas::dgemv_n;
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

#[test]
fn svd_of_25_columns_is_the_largest() {
    assert!(svd(&matrix(30, 25)).is_ok());
}

#[test]
#[should_panic(expected = "30 rows and 26 columns is not ported")]
fn svd_of_26_columns_panics() {
    let _ = svd(&matrix(30, 26));
}

#[test]
#[should_panic(expected = "3 rows and 4 columns is not ported")]
fn svd_of_more_columns_than_rows_panics() {
    let _ = svd(&matrix(3, 4));
}

#[test]
#[should_panic(expected = "svd of a stack of matrices is not ported")]
fn svd_of_three_dimensions_panics() {
    let _ = svd(&NdArray::filled(&[2, 3, 3], 1.0));
}

#[test]
fn expm_of_32_rows_is_the_largest() {
    assert!(expm(&matrix(32, 32)).is_ok());
}

#[test]
#[should_panic(expected = "expm of a matrix of 33 rows is not ported")]
fn expm_of_33_rows_panics() {
    let _ = expm(&matrix(33, 33));
}

#[test]
#[should_panic(expected = "dgemv with 2048 rows is not ported")]
fn dgemv_of_2048_rows_panics() {
    let a = vec![1.0; 2048];
    let mut y = vec![0.0; 2048];
    dgemv_n(2048, 1, 1.0, &a, 2048, &[1.0], false, &mut y);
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
