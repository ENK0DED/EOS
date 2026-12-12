//! The limits of the port: what scipy computes and the port refuses by a panic, as
//! `rust/PORTING.md` lists it. No golden case can hold these, because the reference
//! returns a result there.

use std::convert::Infallible;

use eos_numeric::NdArray;
use eos_scipy::linalg::{expm, svd};
use eos_scipy::openblas::dgemv_n;
use eos_scipy::optimize::{MAX_PARAMETERS, Options, PerParameter, least_squares};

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
        |x: &[f64]| Ok::<_, Infallible>(x.iter().map(|value| value - 0.5).collect()),
        &[0.0; MAX_PARAMETERS],
        &bounded(),
    );
    assert!(fit.is_ok_and(|fit| fit.success));
}

#[test]
#[should_panic(expected = "least_squares of 26 parameters is not ported")]
fn least_squares_of_26_parameters_panics() {
    let _ = least_squares(
        |x: &[f64]| Ok::<_, Infallible>(x.to_vec()),
        &[0.0; MAX_PARAMETERS + 1],
        &bounded(),
    );
}

#[test]
#[should_panic(expected = "least_squares without any bound (trf_no_bounds) is not ported")]
fn least_squares_without_bounds_panics() {
    let _ = least_squares(
        |x: &[f64]| Ok::<_, Infallible>(x.to_vec()),
        &[1.0, 2.0],
        &Options::default(),
    );
}

#[test]
#[should_panic(expected = "residuals whose number changes are not ported")]
fn least_squares_with_a_changing_number_of_residuals_panics() {
    let mut calls = 0;
    let _ = least_squares(
        |x: &[f64]| {
            calls += 1;
            Ok::<_, Infallible>(vec![x[0]; calls])
        },
        &[1.0, 2.0],
        &bounded(),
    );
}
