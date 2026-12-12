//! `scipy.interpolate`: [`RegularGridInterpolator`] for linear interpolation on a grid of
//! two dimensions.
//!
//! scipy 1.17.1: `scipy/interpolate/_rgi.py` (`RegularGridInterpolator.__init__` and
//! `__call__`), `scipy/interpolate/_rgi_cython.pyx` (`find_indices`, `evaluate_linear_2d`)
//! and `scipy/interpolate/_poly_common.pxi` (`find_interval_ascending`). The reference
//! builds the interpolator in `utils/gridinterpolator.py:SwitchableGridInterpolator` with
//! `method="linear"` and `bounds_error=False`, which is all this port does. Golden cases:
//! `scipy/interpolate/*`.
//!
//! The sums are those of scipy's compiled code, which does not fuse a multiplication with
//! an addition in the Linux wheels (the reference says so too). Bit for bit.

use std::fmt;

use eos_numeric::{NdArray, PyException};

/// An exception of [`RegularGridInterpolator`].
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum RegularGridInterpolatorError {
    /// `ValueError`: an axis is neither strictly ascending nor strictly descending.
    PointsNotMonotonic {
        /// The axis, from 0.
        dimension: usize,
    },
    /// `ValueError`: the values have fewer than two dimensions.
    TooFewValueDimensions {
        /// The number of dimensions of the values.
        dimensions: usize,
    },
    /// `ValueError`: an axis has another length than the values along it.
    PointCountMismatch {
        /// The axis, from 0.
        dimension: usize,
        /// The number of points of the axis.
        points: usize,
        /// The length of the values along the axis.
        values: usize,
    },
    /// `IndexError`: the points are an array without dimensions.
    PointsWithoutDimension,
    /// Not an exception of scipy, which interpolates each element of the other
    /// dimensions: the values have more than two dimensions.
    ValueDimensionsNotPorted {
        /// The number of dimensions of the values.
        dimensions: usize,
    },
    /// Not an exception of scipy, which accepts the grid and then reads outside of its
    /// arrays: an axis has no points.
    AxisWithoutPoints {
        /// The axis, from 0.
        dimension: usize,
    },
    /// `ValueError`: points of one dimension with an odd number of elements, which cannot
    /// be read as pairs.
    OddNumberOfCoordinates {
        /// The number of elements.
        size: usize,
    },
    /// `ValueError`: the last dimension of the points is not 2.
    WrongPointDimension {
        /// The length of the last dimension.
        dimension: usize,
    },
}

impl fmt::Display for RegularGridInterpolatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::PointsNotMonotonic { dimension } => write!(
                f,
                "The points in dimension {dimension} must be strictly ascending or descending"
            ),
            Self::TooFewValueDimensions { dimensions } => write!(
                f,
                "There are 2 point arrays, but values has {dimensions} dimensions"
            ),
            Self::PointCountMismatch {
                dimension,
                points,
                values,
            } => write!(
                f,
                "There are {points} points and {values} values in dimension {dimension}"
            ),
            Self::PointsWithoutDimension => f.write_str("tuple index out of range"),
            Self::ValueDimensionsNotPorted { dimensions } => write!(
                f,
                "Not ported: RegularGridInterpolator of values of {dimensions} dimensions, \
                 more than 2. scipy computes there."
            ),
            Self::AxisWithoutPoints { dimension } => write!(
                f,
                "Not ported: RegularGridInterpolator of an axis without points (dimension \
                 {dimension}). scipy reads outside of its arrays there."
            ),
            Self::OddNumberOfCoordinates { size } => {
                write!(f, "cannot reshape array of size {size} into shape (2)")
            }
            Self::WrongPointDimension { dimension } => write!(
                f,
                "The requested sample points xi have dimension {dimension} but this \
                 RegularGridInterpolator has dimension 2"
            ),
        }
    }
}

impl std::error::Error for RegularGridInterpolatorError {}

impl PyException for RegularGridInterpolatorError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::PointsWithoutDimension => "IndexError",
            Self::ValueDimensionsNotPorted { .. } | Self::AxisWithoutPoints { .. } => {
                "NotImplementedError"
            }
            _ => "ValueError",
        }
    }
}

/// `scipy.interpolate.RegularGridInterpolator(points, values, method="linear",
/// bounds_error=False, fill_value=fill_value)` for two axes and float64 values of two
/// dimensions.
///
/// Like scipy, a descending axis is turned around together with the values. An axis may
/// have a single point: the result does not depend on that coordinate then.
///
/// This is the path scipy takes for a float64 array it may write to, which is what the
/// reference passes. For a read-only array of values scipy sums in another order
/// (`_evaluate_linear`) and gives other last bits: not ported.
#[derive(Debug, Clone, PartialEq)]
pub struct RegularGridInterpolator {
    grid: [Vec<f64>; 2],
    values: NdArray<f64>,
    fill_value: Option<f64>,
}

impl RegularGridInterpolator {
    /// Returns the interpolator of the values on the grid of two axes.
    ///
    /// `fill_value` is the value of points outside the grid; `None` extrapolates.
    ///
    /// # Errors
    ///
    /// Like scipy, in its order: an axis that is neither strictly ascending nor strictly
    /// descending (also one with NaN), values of fewer than two dimensions, an axis whose
    /// length differs from that of the values.
    ///
    ///
    /// Two errors are not exceptions of scipy, both after its own checks:
    /// [`RegularGridInterpolatorError::ValueDimensionsNotPorted`] for values of more than
    /// two dimensions (scipy interpolates each element of the other dimensions), and
    /// [`RegularGridInterpolatorError::AxisWithoutPoints`] (scipy accepts such a grid and
    /// then reads outside of its arrays).
    pub fn new(
        points: [&[f64]; 2],
        values: &NdArray<f64>,
        fill_value: Option<f64>,
    ) -> Result<Self, RegularGridInterpolatorError> {
        let mut grid = [points[0].to_vec(), points[1].to_vec()];
        let mut descending = [false; 2];
        for (dimension, axis) in grid.iter_mut().enumerate() {
            if !axis.windows(2).all(|pair| pair[1] > pair[0]) {
                if axis.windows(2).all(|pair| pair[1] < pair[0]) {
                    descending[dimension] = true;
                    axis.reverse();
                } else {
                    return Err(RegularGridInterpolatorError::PointsNotMonotonic { dimension });
                }
            }
        }
        let shape = values.shape();
        if shape.len() < 2 {
            return Err(RegularGridInterpolatorError::TooFewValueDimensions {
                dimensions: shape.len(),
            });
        }
        for (dimension, axis) in grid.iter().enumerate() {
            if shape[dimension] != axis.len() {
                return Err(RegularGridInterpolatorError::PointCountMismatch {
                    dimension,
                    points: axis.len(),
                    values: shape[dimension],
                });
            }
        }
        if shape.len() != 2 {
            return Err(RegularGridInterpolatorError::ValueDimensionsNotPorted {
                dimensions: shape.len(),
            });
        }
        if let Some(dimension) = shape.iter().position(|&length| length == 0) {
            return Err(RegularGridInterpolatorError::AxisWithoutPoints { dimension });
        }
        let mut flipped = values.clone();
        for row in 0..shape[0] {
            for column in 0..shape[1] {
                let from_row = if descending[0] {
                    shape[0] - 1 - row
                } else {
                    row
                };
                let from_column = if descending[1] {
                    shape[1] - 1 - column
                } else {
                    column
                };
                flipped[[row, column]] = values[[from_row, from_column]];
            }
        }
        Ok(Self {
            grid,
            values: flipped,
            fill_value,
        })
    }

    /// Returns the points of each axis, ascending (`grid` of scipy).
    #[must_use]
    pub fn grid(&self) -> [&[f64]; 2] {
        [&self.grid[0], &self.grid[1]]
    }

    /// Returns the values on the ascending grid (`values` of scipy).
    #[must_use]
    pub fn values(&self) -> &NdArray<f64> {
        &self.values
    }

    /// Returns the value of points outside the grid, `None` if they are extrapolated.
    #[must_use]
    pub fn fill_value(&self) -> Option<f64> {
        self.fill_value
    }

    /// Returns the interpolated values at the points `xi`, as calling the interpolator
    /// does in Python.
    ///
    /// `xi` has the shape `(..., 2)` and the result the shape `(...)`. Like scipy, points
    /// of one dimension are read as pairs: `[x0, y0, x1, y1]` are two points and give two
    /// values. A point with a NaN coordinate gives NaN; a point outside the grid gives the
    /// fill value, or is extrapolated from the cell at the edge without one.
    ///
    /// # Errors
    ///
    /// Like scipy: `IndexError` for points without dimension, `ValueError` for an odd
    /// number of elements in one dimension and for a last dimension other than 2.
    pub fn call(&self, xi: &NdArray<f64>) -> Result<NdArray<f64>, RegularGridInterpolatorError> {
        // `_ndim_coords_from_arrays` and `_prepare_xi`.
        let shape = xi.shape();
        let result_shape: Vec<usize> = match shape {
            [] => return Err(RegularGridInterpolatorError::PointsWithoutDimension),
            [size] if size % 2 != 0 => {
                return Err(RegularGridInterpolatorError::OddNumberOfCoordinates { size: *size });
            }
            [size] => vec![size / 2],
            [leading @ .., 2] => leading.to_vec(),
            [.., dimension] => {
                return Err(RegularGridInterpolatorError::WrongPointDimension {
                    dimension: *dimension,
                });
            }
        };
        let (points, _) = xi.as_slice().as_chunks::<2>();

        // `find_indices`: the hint of the search goes on from point to point and from
        // the first axis to the second.
        let mut hint: i32 = 0;
        let mut indices = [vec![-1_i32; points.len()], vec![-1_i32; points.len()]];
        let mut distances = [vec![0.0; points.len()], vec![0.0; points.len()]];
        for (dimension, axis) in self.grid.iter().enumerate() {
            if axis.len() == 1 {
                continue;
            }
            for (point, coordinates) in points.iter().enumerate() {
                let value = coordinates[dimension];
                hint = find_interval_ascending(axis, value, hint);
                indices[dimension][point] = hint;
                distances[dimension][point] = if value.is_nan() {
                    f64::NAN
                } else {
                    let low = usize::try_from(hint).expect("an interval for a number");
                    (value - axis[low]) / (axis[low + 1] - axis[low])
                };
            }
        }

        // `evaluate_linear_2d`. scipy leaves the result of a point with a NaN coordinate
        // unset and overwrites it with NaN below.
        let values = &self.values;
        let single = [self.grid[0].len() == 1, self.grid[1].len() == 1];
        let mut result = vec![f64::NAN; points.len()];
        for (point, target) in result.iter_mut().enumerate() {
            let (i0, i1) = (indices[0][point], indices[1][point]);
            let (y0, y1) = (distances[0][point], distances[1][point]);
            if single[0] && single[1] {
                *target = values[[0, 0]];
            } else if single[1] {
                if let Ok(i0) = usize::try_from(i0) {
                    *target = values[[i0, 0]] * (1.0 - y0) + values[[i0 + 1, 0]] * y0;
                }
            } else if single[0] {
                if let Ok(i1) = usize::try_from(i1) {
                    *target = values[[0, i1]] * (1.0 - y1) + values[[0, i1 + 1]] * y1;
                }
            } else if let (Ok(i0), Ok(i1)) = (usize::try_from(i0), usize::try_from(i1)) {
                // The sum starts at 0.0: four terms of -0.0 give 0.0.
                let mut sum = 0.0;
                sum += values[[i0, i1]] * (1.0 - y0) * (1.0 - y1);
                sum += values[[i0, i1 + 1]] * (1.0 - y0) * y1;
                sum += values[[i0 + 1, i1]] * y0 * (1.0 - y1);
                sum += values[[i0 + 1, i1 + 1]] * y0 * y1;
                *target = sum;
            }
        }

        for (target, coordinates) in result.iter_mut().zip(points) {
            if let Some(fill_value) = self.fill_value {
                // `_find_out_of_bounds`
                let outside = coordinates
                    .iter()
                    .zip(&self.grid)
                    .any(|(&x, axis)| x < axis[0] || x > axis[axis.len() - 1]);
                if outside {
                    *target = fill_value;
                }
            }
            if coordinates.iter().any(|x| x.is_nan()) {
                *target = f64::NAN;
            }
        }
        Ok(NdArray::from_vec(&result_shape, result).expect("one value per point"))
    }
}

/// Returns the interval `i` of an ascending axis with `x[i] <= xval < x[i + 1]`:
/// `find_interval_ascending` with `extrapolate=1`.
///
/// Below the axis it is the first interval, above it and at its last point the last one,
/// and -1 for NaN. `prev_interval` is where the search starts (the interval of the point
/// before); the result does not depend on it for a strictly ascending axis.
fn find_interval_ascending(x: &[f64], xval: f64, prev_interval: i32) -> i32 {
    let nx = i32::try_from(x.len()).expect("an axis of fewer than 2^31 points");
    let at = |index: i32| x[usize::try_from(index).expect("an index of the axis")];
    let mut interval = prev_interval;
    if interval < 0 || interval >= nx {
        interval = 0;
    }
    let (a, b) = (at(0), at(nx - 1));
    #[allow(clippy::float_cmp)] // the last point itself closes the last interval
    if !(a <= xval && xval <= b) {
        if xval < a {
            0
        } else if xval > b {
            nx - 2
        } else {
            -1
        }
    } else if xval == b {
        nx - 2
    } else {
        // Binary search that starts at the interval of the point before.
        let (mut low, mut high) = if xval >= at(interval) {
            (interval, nx - 2)
        } else {
            (0, interval)
        };
        if xval < at(low + 1) {
            high = low;
        }
        while low < high {
            let mid = (high + low) / 2;
            if xval < at(mid) {
                high = mid;
            } else if xval >= at(mid + 1) {
                low = mid + 1;
            } else {
                low = mid;
                break;
            }
        }
        low
    }
}
