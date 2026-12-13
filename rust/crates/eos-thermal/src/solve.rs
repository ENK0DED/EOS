//! Small dense systems for the presence fit and thermal reference state.
use crate::{Error, Result};

/// `np.linalg.solve(matrix, rhs)` by Gaussian elimination with partial pivoting; `matrix`
/// is `n` rows of `n`.
///
/// # Errors
///
/// `LinAlgError("Singular matrix")` for an exactly singular matrix, as LAPACK reports it.
pub(crate) fn solve(mut matrix: Vec<Vec<f64>>, mut rhs: Vec<f64>) -> Result<Vec<f64>> {
    let n = rhs.len();
    let singular = || Error::Other {
        class: "LinAlgError",
        message: "Singular matrix".to_owned(),
    };
    if matrix.len() != n || matrix.iter().any(|row| row.len() != n) {
        return Err(Error::value(
            "solve needs a square matrix of the size of the rhs",
        ));
    }
    for column in 0..n {
        let pivot = (column..n)
            .max_by(|&a, &b| matrix[a][column].abs().total_cmp(&matrix[b][column].abs()))
            .unwrap_or(column);
        if matrix[pivot][column] == 0.0 {
            return Err(singular());
        }
        matrix.swap(column, pivot);
        rhs.swap(column, pivot);
        for row in column + 1..n {
            let factor = matrix[row][column] / matrix[column][column];
            if factor == 0.0 {
                continue;
            }
            let (upper, lower) = matrix.split_at_mut(row);
            for (target, source) in lower[0][column..].iter_mut().zip(&upper[column][column..]) {
                *target -= factor * source;
            }
            rhs[row] -= factor * rhs[column];
        }
    }
    let mut solution = vec![0.0; n];
    for row in (0..n).rev() {
        let tail: f64 = (row + 1..n).map(|k| matrix[row][k] * solution[k]).sum();
        solution[row] = (rhs[row] - tail) / matrix[row][row];
    }
    Ok(solution)
}
