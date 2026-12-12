//! Helpers of the replays of the golden cases.

#![allow(dead_code)] // each test file uses some of them

use eos_numeric::NdArray;
use eos_parity::{Call, Error, Value};

/// Returns a list argument of arrays.
pub fn arrays(call: &Call, name: &str) -> Result<Vec<NdArray<f64>>, Error> {
    call.arg(name)?
        .as_list()?
        .iter()
        .map(Value::to_ndarray_f64)
        .collect()
}

/// Returns a list argument of floats.
pub fn floats(call: &Call, name: &str) -> Result<Vec<f64>, Error> {
    call.arg(name)?
        .as_list()?
        .iter()
        .map(Value::as_f64)
        .collect()
}

/// Returns the list of arrays as a value.
pub fn list_of(arrays: &[NdArray<f64>]) -> Value {
    Value::list(arrays.iter().map(Value::from))
}

/// Returns the rows and columns of a matrix.
pub fn dimensions(matrix: &NdArray<f64>) -> (usize, usize) {
    let shape = matrix.shape();
    assert_eq!(shape.len(), 2, "a matrix has two dimensions");
    (shape[0], shape[1])
}

/// Returns the elements of a matrix in column-major order, as Fortran code reads them.
pub fn column_major(matrix: &NdArray<f64>) -> Vec<f64> {
    let (rows, columns) = dimensions(matrix);
    let mut data = Vec::with_capacity(rows * columns);
    for column in 0..columns {
        for row in 0..rows {
            data.push(matrix[[row, column]]);
        }
    }
    data
}

/// Returns the matrix of elements in column-major order.
pub fn from_column_major(data: &[f64], rows: usize, columns: usize) -> NdArray<f64> {
    let mut matrix = NdArray::filled(&[rows, columns], 0.0);
    for column in 0..columns {
        for row in 0..rows {
            matrix[[row, column]] = data[row + rows * column];
        }
    }
    matrix
}
