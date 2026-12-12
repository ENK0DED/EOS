//! The module `akkudoktoreos.utils.gridinterpolator` of the reference: linear interpolation
//! on a grid of two dimensions with numpy ([`LinearGridInterpolator`]) or with scipy
//! ([`SwitchableGridInterpolator`]), and the reader of the pickled tables
//! ([`load_grid_interpolator`]).
//!
//! The reference evaluates the self-consumption table of `akkudoktoreos/data` through
//! `prediction/interpolator.py` and `optimization/kernel/selfconsumption.py`. Golden cases:
//! `scipy/gridinterpolator/*`. Both backends are bit for bit.
//!
//! What differs from the Python module:
//!
//! - `configured_grid_interpolator_backend` is not ported: [`SwitchableGridInterpolator::call`]
//!   takes the backend as an argument, where Python asks a callable on every call.
//! - [`load_grid_interpolator`] takes the bytes of the file, not a path or an open file.
//! - The two backends do not give the same result everywhere, in Python as here: see
//!   [`SwitchableGridInterpolator`].

use std::fmt;
use std::str::FromStr;

use eos_numeric::{NdArray, PyException, np};

use crate::interpolate::{RegularGridInterpolator, RegularGridInterpolatorError};
use crate::pickle::{self, Object};

pub use crate::pickle::PickleError;

/// An exception of this module.
#[derive(Debug, Clone, PartialEq, Eq)]
pub enum GridInterpolatorError {
    /// `ValueError`: the grid does not have two axes.
    GridDimensions {
        /// The number of axes.
        dimensions: usize,
    },
    /// `ValueError`: an axis has fewer than two points or is not one-dimensional.
    TooFewPoints,
    /// `ValueError`: an axis is not strictly ascending (also one with NaN).
    NotAscending,
    /// `ValueError`: the shape of the values is not that of the grid.
    ValuesShape {
        /// The shape of the values.
        shape: Vec<usize>,
        /// The numbers of points of the two axes.
        grid: [usize; 2],
    },
    /// `ValueError`: the last dimension of the points is not 2.
    PointCoordinates {
        /// The length of the last dimension.
        coordinates: usize,
    },
    /// `IndexError`: the points are an array without dimensions.
    PointsWithoutDimension,
    /// An exception of scipy's interpolator (the scipy backend).
    Scipy(RegularGridInterpolatorError),
    /// An exception of reading the pickle.
    Pickle(PickleError),
    /// `pickle.UnpicklingError`: the pickle holds another object than an interpolator.
    NotAnInterpolator,
    /// `pickle.UnpicklingError`: the interpolator has another method than `linear`.
    UnsupportedMethod(String),
    /// `pickle.UnpicklingError`: the interpolator raises for points outside the grid.
    BoundsError,
    /// `AttributeError`: the pickle sets no state on the interpolator.
    MissingState,
    /// `AttributeError`: the state of the interpolator is no dict.
    StateWithoutGet {
        /// The name of the Python type of the state.
        type_name: &'static str,
    },
    /// `KeyError`: the state has no grid or no values.
    MissingKey(&'static str),
    /// `TypeError`: the grid of the state has no length.
    GridWithoutLength {
        /// The name of the Python type of the grid.
        type_name: &'static str,
    },
    /// `ValueError`: no backend of that name.
    InvalidBackend(String),
}

/// Formats a shape like Python formats a tuple of ints.
fn python_tuple(shape: &[usize]) -> String {
    match shape {
        [single] => format!("({single},)"),
        _ => {
            let items: Vec<String> = shape.iter().map(ToString::to_string).collect();
            format!("({})", items.join(", "))
        }
    }
}

impl fmt::Display for GridInterpolatorError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::GridDimensions { dimensions } => {
                write!(f, "Expected a 2-D grid, got {dimensions} dimensions.")
            }
            Self::TooFewPoints => f.write_str("Every grid axis needs at least two points."),
            Self::NotAscending => f.write_str("Grid axes must be strictly ascending."),
            Self::ValuesShape { shape, grid } => write!(
                f,
                "Values shape {} does not match the grid ({}, {}).",
                python_tuple(shape),
                grid[0],
                grid[1]
            ),
            Self::PointCoordinates { coordinates } => {
                write!(f, "Points must have 2 coordinates, got {coordinates}.")
            }
            Self::PointsWithoutDimension => f.write_str("tuple index out of range"),
            Self::Scipy(error) => error.fmt(f),
            Self::Pickle(error) => error.fmt(f),
            Self::NotAnInterpolator => f.write_str("File does not hold a RegularGridInterpolator."),
            Self::UnsupportedMethod(method) => {
                write!(f, "Unsupported interpolation method {method}.")
            }
            Self::BoundsError => {
                f.write_str("Interpolators with bounds_error=True are not supported.")
            }
            Self::MissingState => {
                f.write_str("'_PickledRegularGridInterpolator' object has no attribute 'state'")
            }
            Self::StateWithoutGet { type_name } => {
                write!(f, "'{type_name}' object has no attribute 'get'")
            }
            Self::MissingKey(key) => write!(f, "'{key}'"),
            Self::GridWithoutLength { type_name } => {
                write!(f, "object of type '{type_name}' has no len()")
            }
            Self::InvalidBackend(name) => {
                write!(f, "'{name}' is not a valid GridInterpolatorBackend")
            }
        }
    }
}

impl std::error::Error for GridInterpolatorError {}

impl PyException for GridInterpolatorError {
    fn class_name(&self) -> &'static str {
        match self {
            Self::PointsWithoutDimension => "IndexError",
            Self::Scipy(error) => error.class_name(),
            Self::Pickle(error) => error.class_name(),
            Self::NotAnInterpolator | Self::UnsupportedMethod(_) | Self::BoundsError => {
                "UnpicklingError"
            }
            Self::MissingState | Self::StateWithoutGet { .. } => "AttributeError",
            Self::MissingKey(_) => "KeyError",
            Self::GridWithoutLength { .. } => "TypeError",
            _ => "ValueError",
        }
    }
}

impl From<RegularGridInterpolatorError> for GridInterpolatorError {
    fn from(error: RegularGridInterpolatorError) -> Self {
        Self::Scipy(error)
    }
}

impl From<PickleError> for GridInterpolatorError {
    fn from(error: PickleError) -> Self {
        Self::Pickle(error)
    }
}

/// `LinearGridInterpolator`: piecewise bilinear interpolation on a grid of two dimensions
/// with numpy.
///
/// It follows scipy's `RegularGridInterpolator(grid, values, method="linear",
/// bounds_error=False, fill_value=fill_value)`: points outside the grid get the fill value
/// (or are extrapolated without one), points with a NaN coordinate get NaN.
#[derive(Debug, Clone, PartialEq)]
pub struct LinearGridInterpolator {
    grid: [Vec<f64>; 2],
    values: NdArray<f64>,
    fill_value: Option<f64>,
}

impl LinearGridInterpolator {
    /// Returns the interpolator of the values on a grid.
    ///
    /// `grid` holds the points of each axis. The Python default of `fill_value` is NaN;
    /// `None` extrapolates.
    ///
    /// # Errors
    ///
    /// Like the reference, in its order: a grid that does not have two axes; then per
    /// axis one that is not one-dimensional or has fewer than two points, and one that is
    /// not strictly ascending; then values of another shape than the grid.
    pub fn new(
        grid: &[NdArray<f64>],
        values: &NdArray<f64>,
        fill_value: Option<f64>,
    ) -> Result<Self, GridInterpolatorError> {
        let [first, second] = grid else {
            return Err(GridInterpolatorError::GridDimensions {
                dimensions: grid.len(),
            });
        };
        for axis in [first, second] {
            if axis.shape().len() != 1 || axis.len() < 2 {
                return Err(GridInterpolatorError::TooFewPoints);
            }
            // `np.all(np.diff(axis) > 0)`
            if !axis
                .as_slice()
                .windows(2)
                .all(|pair| pair[1] - pair[0] > 0.0)
            {
                return Err(GridInterpolatorError::NotAscending);
            }
        }
        if values.shape() != [first.len(), second.len()] {
            return Err(GridInterpolatorError::ValuesShape {
                shape: values.shape().to_vec(),
                grid: [first.len(), second.len()],
            });
        }
        Ok(Self {
            grid: [first.as_slice().to_vec(), second.as_slice().to_vec()],
            values: values.clone(),
            fill_value,
        })
    }

    /// Returns the points of each axis (`grid`).
    #[must_use]
    pub fn grid(&self) -> [&[f64]; 2] {
        [&self.grid[0], &self.grid[1]]
    }

    /// Returns the values on the grid (`values`).
    #[must_use]
    pub fn values(&self) -> &NdArray<f64> {
        &self.values
    }

    /// Returns the value of points outside the grid, `None` if they are extrapolated
    /// (`fill_value`).
    #[must_use]
    pub fn fill_value(&self) -> Option<f64> {
        self.fill_value
    }

    /// Returns the interpolated values at the points `xi` of shape `(..., 2)`, as calling
    /// the interpolator does in Python. The result has the shape `(...)`.
    ///
    /// # Errors
    ///
    /// `IndexError` for points without dimension, `ValueError` for a last dimension other
    /// than 2.
    pub fn call(&self, xi: &NdArray<f64>) -> Result<NdArray<f64>, GridInterpolatorError> {
        let Some((&coordinates, result_shape)) = xi.shape().split_last() else {
            return Err(GridInterpolatorError::PointsWithoutDimension);
        };
        if coordinates != 2 {
            return Err(GridInterpolatorError::PointCoordinates { coordinates });
        }
        let (points, _) = xi.as_slice().as_chunks::<2>();
        let values = &self.values;
        let mut result = Vec::with_capacity(points.len());
        for point in points {
            let mut index = [0_usize; 2];
            let mut distance = [0.0_f64; 2];
            let mut out_of_bounds = false;
            for (dimension, axis) in self.grid.iter().enumerate() {
                let coordinate = point[dimension];
                // The interval i with axis[i] <= x < axis[i + 1]; the last one also takes
                // x == axis[-1], and points outside extrapolate from the edges. A NaN
                // sorts behind the axis.
                let low = np::searchsorted_right(axis, coordinate)
                    .saturating_sub(1)
                    .min(axis.len() - 2);
                index[dimension] = low;
                distance[dimension] = (coordinate - axis[low]) / (axis[low + 1] - axis[low]);
                out_of_bounds |= coordinate < axis[0];
                out_of_bounds |= coordinate > axis[axis.len() - 1];
            }
            let [i0, i1] = index;
            let [y0, y1] = distance;
            // Other than scipy the sum does not start at 0.0: four terms of -0.0 stay -0.0.
            let mut value = values[[i0, i1]] * (1.0 - y0) * (1.0 - y1);
            value += values[[i0, i1 + 1]] * (1.0 - y0) * y1;
            value += values[[i0 + 1, i1]] * y0 * (1.0 - y1);
            value += values[[i0 + 1, i1 + 1]] * y0 * y1;
            if let Some(fill_value) = self.fill_value
                && out_of_bounds
            {
                value = fill_value;
            }
            if point.iter().any(|coordinate| coordinate.is_nan()) {
                value = f64::NAN;
            }
            result.push(value);
        }
        Ok(NdArray::from_vec(result_shape, result).expect("one value per point"))
    }
}

/// `GridInterpolatorBackend`: how the self-consumption tables are evaluated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum GridInterpolatorBackend {
    /// `"scipy"`: scipy's `RegularGridInterpolator`, the default of the reference.
    Scipy,
    /// `"numpy"`: [`LinearGridInterpolator`].
    Numpy,
}

impl GridInterpolatorBackend {
    /// Returns the value of the enum member, `"scipy"` or `"numpy"`.
    #[must_use]
    pub fn as_str(self) -> &'static str {
        match self {
            Self::Scipy => "scipy",
            Self::Numpy => "numpy",
        }
    }
}

impl fmt::Display for GridInterpolatorBackend {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

impl FromStr for GridInterpolatorBackend {
    type Err = GridInterpolatorError;

    /// Returns `GridInterpolatorBackend(name)`.
    ///
    /// # Errors
    ///
    /// `ValueError` for another name than `scipy` and `numpy`.
    fn from_str(name: &str) -> Result<Self, Self::Err> {
        match name {
            "scipy" => Ok(Self::Scipy),
            "numpy" => Ok(Self::Numpy),
            _ => Err(GridInterpolatorError::InvalidBackend(name.to_owned())),
        }
    }
}

/// `SwitchableGridInterpolator`: evaluates a table with scipy or with
/// [`LinearGridInterpolator`].
///
/// The scipy interpolator is built from the grid, the values and the fill value of the
/// table with `method="linear"` and `bounds_error=False` (in Python on its first use).
///
/// The two backends agree in the value of every point of two dimensions, but not in
/// everything (the docstring of the reference calls them bit-identical):
///
/// - Where all four terms of the sum are `-0.0`, numpy gives `-0.0` and scipy `0.0`
///   (scipy's sum starts at `0.0`).
/// - Points of one dimension: numpy takes `[x, y]` as one point and returns a value
///   without dimension, and raises for other lengths; scipy reads pairs and returns one
///   value per pair.
/// - The messages of the exceptions differ.
#[derive(Debug, Clone, PartialEq)]
pub struct SwitchableGridInterpolator {
    linear: LinearGridInterpolator,
    scipy: RegularGridInterpolator,
}

impl SwitchableGridInterpolator {
    /// Returns the interpolator of a table, as [`load_grid_interpolator`] loads it.
    #[must_use]
    pub fn new(linear: LinearGridInterpolator) -> Self {
        let scipy =
            RegularGridInterpolator::new(linear.grid(), linear.values(), linear.fill_value())
                .expect("a grid LinearGridInterpolator accepted is one scipy accepts");
        Self { linear, scipy }
    }

    /// Returns the points of each axis (`grid`).
    #[must_use]
    pub fn grid(&self) -> [&[f64]; 2] {
        self.linear.grid()
    }

    /// Returns the values on the grid (`values`).
    #[must_use]
    pub fn values(&self) -> &NdArray<f64> {
        self.linear.values()
    }

    /// Returns the value of points outside the grid (`fill_value`).
    #[must_use]
    pub fn fill_value(&self) -> Option<f64> {
        self.linear.fill_value()
    }

    /// Returns the interpolated values at the points `xi` with a backend, as calling the
    /// interpolator does in Python when its `backend` callable returns that backend.
    ///
    /// In Python every value other than `"numpy"` selects scipy, also a misspelled one.
    ///
    /// # Errors
    ///
    /// Those of [`LinearGridInterpolator::call`] or of [`RegularGridInterpolator::call`].
    pub fn call(
        &self,
        backend: GridInterpolatorBackend,
        xi: &NdArray<f64>,
    ) -> Result<NdArray<f64>, GridInterpolatorError> {
        match backend {
            GridInterpolatorBackend::Numpy => self.linear.call(xi),
            GridInterpolatorBackend::Scipy => Ok(self.scipy.call(xi)?),
        }
    }
}

/// Returns an error for something of a pickle that is not ported.
fn unsupported<T>(what: impl Into<String>) -> Result<T, GridInterpolatorError> {
    Err(PickleError::Unsupported(what.into()).into())
}

/// Returns `np.asarray(object, dtype=float)` of an array or of a flat sequence of numbers.
fn to_array(object: &Object) -> Result<NdArray<f64>, GridInterpolatorError> {
    // Integers above 2^53 round to the nearest double, as numpy converts them.
    #[allow(clippy::cast_precision_loss)]
    let number = |item: &Object| match item {
        Object::Int(value) => Ok(*value as f64),
        Object::Float(value) => Ok(*value),
        Object::Bool(value) => Ok(f64::from(u8::from(*value))),
        other => unsupported(format!("an array from a {}", other.type_name())),
    };
    let flat = |items: &[Object]| {
        let values = items.iter().map(number).collect::<Result<Vec<f64>, _>>()?;
        Ok(NdArray::from_vec(&[values.len()], values).expect("one dimension"))
    };
    match object {
        Object::Array(array) => {
            let array = array.borrow();
            // An array without a state is the empty one `_reconstruct` made.
            let shape = array.shape.clone().unwrap_or_else(|| vec![0]);
            Ok(NdArray::from_vec(&shape, array.values.clone()).expect("the shape of the state"))
        }
        Object::Tuple(items) => flat(items),
        Object::List(items) => flat(&items.borrow()),
        scalar => Ok(NdArray::from_vec(&[], vec![number(scalar)?]).expect("one element")),
    }
}

/// Returns the axes of the grid of a state: the items of a tuple or a list, or the rows
/// of an array.
fn grid_axes(grid: &Object) -> Result<Vec<NdArray<f64>>, GridInterpolatorError> {
    match grid {
        Object::Tuple(items) => items.iter().map(to_array).collect(),
        Object::List(items) => items.borrow().iter().map(to_array).collect(),
        Object::Array(_) => {
            let array = to_array(grid)?;
            let Some((&rows, row_shape)) = array.shape().split_first() else {
                return unsupported("a grid that is an array without dimensions");
            };
            if rows == 0 {
                return Ok(Vec::new());
            }
            let row_length = array.len() / rows;
            Ok(array
                .as_slice()
                .chunks(row_length.max(1))
                .take(rows)
                .map(|row| {
                    let row = if row_length == 0 { &[][..] } else { row };
                    NdArray::from_vec(row_shape, row.to_vec()).expect("a row of the array")
                })
                .collect())
        }
        Object::None | Object::Bool(_) | Object::Int(_) | Object::Float(_) => {
            Err(GridInterpolatorError::GridWithoutLength {
                type_name: grid.type_name(),
            })
        }
        other => unsupported(format!("a grid that is a {}", other.type_name())),
    }
}

/// Returns whether Python takes an object for true (`if object:`).
fn is_true(object: &Object) -> Result<bool, GridInterpolatorError> {
    Ok(match object {
        Object::None => false,
        Object::Bool(value) => *value,
        Object::Int(value) => *value != 0,
        Object::Float(value) => *value != 0.0,
        Object::Str(value) => !value.is_empty(),
        Object::Bytes(value) => !value.is_empty(),
        Object::Tuple(items) => !items.is_empty(),
        Object::List(items) => !items.borrow().is_empty(),
        Object::Dict(items) => !items.borrow().is_empty(),
        Object::Array(_) => return unsupported("an array as bounds_error"),
        Object::Global(_) | Object::Interpolator(_) | Object::Dtype(_) => true,
    })
}

/// `load_grid_interpolator`: loads a pickled linear `RegularGridInterpolator` of two
/// dimensions, as scipy pickles it, without scipy.
///
/// `pickled` holds the bytes of the file (Python takes a path or an open file). Like the
/// reference, the reader lets through scipy's `RegularGridInterpolator`, scipy's
/// `asarray` and the names numpy arrays are rebuilt with, and nothing else: pickles of
/// protocol 3 and 4 load; those of protocol 0 to 2 and 5 name other objects (`copy_reg`,
/// `_codecs.encode`, `numpy._core.numeric._frombuffer`) and are rejected, in Python too.
/// The grid, the values and the fill value are read from the state of the object
/// (`_grid`, `_values`, `fill_value`), arrays are converted to float64.
///
/// # Errors
///
/// The exceptions of the reference, with their classes and messages:
/// `pickle.UnpicklingError` for another object in the pickle, for a pickle that is not an
/// interpolator, for another method than `linear` and for `bounds_error=True`; the
/// exceptions of Python's unpickler for data that is cut off or no pickle; the
/// `ValueError`s of [`LinearGridInterpolator::new`]; `KeyError` for a state without grid
/// or values.
///
/// [`PickleError::Unsupported`] is not an exception of the reference: it stands for a
/// pickle that Python reads further than this reader does (see the module `pickle` of
/// this crate), and for a state with values of other types than the reader converts (a
/// method that is no string, a fill value that is no number, nested lists as arrays).
pub fn load_grid_interpolator(
    pickled: &[u8],
) -> Result<LinearGridInterpolator, GridInterpolatorError> {
    let Object::Interpolator(state) = pickle::load(pickled)? else {
        return Err(GridInterpolatorError::NotAnInterpolator);
    };
    let Some(state) = state.borrow().clone() else {
        return Err(GridInterpolatorError::MissingState);
    };
    if !matches!(state, Object::Dict(_)) {
        return Err(GridInterpolatorError::StateWithoutGet {
            type_name: state.type_name(),
        });
    }
    match state.get("method") {
        Some(Object::Str(method)) if &*method == "linear" => {}
        Some(Object::Str(method)) => {
            return Err(GridInterpolatorError::UnsupportedMethod(method.to_string()));
        }
        Some(Object::Int(method)) => {
            return Err(GridInterpolatorError::UnsupportedMethod(method.to_string()));
        }
        Some(Object::Bool(method)) => {
            let text = if method { "True" } else { "False" };
            return Err(GridInterpolatorError::UnsupportedMethod(text.to_owned()));
        }
        Some(Object::None) | None => {
            return Err(GridInterpolatorError::UnsupportedMethod("None".to_owned()));
        }
        Some(other) => return unsupported(format!("a method that is a {}", other.type_name())),
    }
    if let Some(bounds_error) = state.get("bounds_error")
        && is_true(&bounds_error)?
    {
        return Err(GridInterpolatorError::BoundsError);
    }
    let grid = state
        .get("_grid")
        .ok_or(GridInterpolatorError::MissingKey("_grid"))?;
    let values = state
        .get("_values")
        .ok_or(GridInterpolatorError::MissingKey("_values"))?;
    // Integers above 2^53 round to the nearest double, as numpy stores them in the result.
    #[allow(clippy::cast_precision_loss)]
    let fill_value = match state.get("fill_value") {
        Some(Object::None) | None => None,
        Some(Object::Float(value)) => Some(value),
        Some(Object::Int(value)) => Some(value as f64),
        Some(Object::Bool(value)) => Some(f64::from(u8::from(value))),
        Some(other) => {
            return unsupported(format!("a fill value that is a {}", other.type_name()));
        }
    };
    // `LinearGridInterpolator.__init__` asks for the length of the grid first and then
    // converts the axes and the values.
    let axes = grid_axes(&grid)?;
    if axes.len() != 2 {
        return Err(GridInterpolatorError::GridDimensions {
            dimensions: axes.len(),
        });
    }
    LinearGridInterpolator::new(&axes, &to_array(&values)?, fill_value)
}
