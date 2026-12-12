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

/// Returns a value of the port with the memory layout and the read-only mark that the
/// arrays of the record have at the same places.
///
/// The loader of the port returns owned arrays in C order. The reference keeps the
/// layout of the pickle: the values of a column-major pickle stay in Fortran order, and
/// the axes of a grid that is a column-major matrix are strided views of its rows
/// (`rust/PORTING.md`, the section on scipy).
pub fn layouts_as_recorded(actual: Value, recorded: &Value) -> Value {
    match (actual, recorded) {
        (Value::Array(array), Value::Array(recorded)) => Value::Array(array.as_recorded(recorded)),
        (Value::List(items), Value::List(recorded)) if items.len() == recorded.len() => {
            Value::List(
                items
                    .into_iter()
                    .zip(recorded)
                    .map(|(item, recorded)| layouts_as_recorded(item, recorded))
                    .collect(),
            )
        }
        (Value::Map(entries), Value::Map(recorded)) => Value::map(
            entries
                .iter()
                .map(|(key, value)| {
                    let value = value.clone();
                    let value = match recorded.get(key) {
                        Some(recorded) => layouts_as_recorded(value, recorded),
                        None => value,
                    };
                    (key.clone(), value)
                })
                .collect::<Vec<_>>(),
        ),
        (actual, _) => actual,
    }
}
