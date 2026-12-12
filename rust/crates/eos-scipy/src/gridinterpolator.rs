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
use crate::pickle::{self, Id, Node, Pickle, PickledArray};
use crate::pyrepr::str_repr;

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
                write!(
                    f,
                    "{} is not a valid GridInterpolatorBackend",
                    str_repr(name)
                )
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

/// Returns `float(item)` of an item of a list that numpy converts to doubles; `None`
/// for an item that is no number. `None` of Python becomes NaN.
fn number(pickle: &Pickle<'_>, id: Id) -> Result<Option<f64>, GridInterpolatorError> {
    // Integers above 2^53 round to the nearest double, as Python converts them.
    #[allow(clippy::cast_precision_loss)]
    Ok(Some(match pickle.node(id) {
        Node::Int(value) => *value as f64,
        Node::Long(bytes) => match pickle::long_to_f64(bytes) {
            Some(value) => value,
            None => {
                return Err(pickle::raised::<()>(
                    "OverflowError",
                    "int too large to convert to float",
                )
                .expect_err("an error")
                .into());
            }
        },
        Node::Float(value) => *value,
        Node::Bool(value) => f64::from(u8::from(*value)),
        Node::None => f64::NAN,
        _ => return Ok(None),
    }))
}

/// Returns `np.asarray(object, dtype=float)` of an array, a number, a list of numbers or
/// a list of lists of numbers of one length (tuples count as lists).
///
/// `limit` bounds the elements of nested lists: a pickle can name one row many times,
/// and the table would then have more elements than the pickle has bytes.
fn to_array(
    pickle: &Pickle<'_>,
    id: Id,
    limit: usize,
) -> Result<NdArray<f64>, GridInterpolatorError> {
    let not_ported = |id: Id| {
        unsupported(format!(
            "an array from a list with a {}",
            pickle.type_name(id)
        ))
    };
    match pickle.node(id) {
        Node::Array(array) => {
            let values = pickle.array_values(array)?;
            Ok(NdArray::from_vec(array.shape(), values).expect("the shape of the state"))
        }
        Node::Tuple(items) | Node::List(items) => {
            let rows: Vec<&[Id]> = items
                .iter()
                .filter_map(|&item| match pickle.node(item) {
                    Node::Tuple(row) | Node::List(row) => Some(row.as_slice()),
                    _ => None,
                })
                .collect();
            if rows.is_empty() {
                let mut values = Vec::with_capacity(items.len());
                for &item in items {
                    match number(pickle, item)? {
                        Some(value) => values.push(value),
                        None => return not_ported(item),
                    }
                }
                return Ok(NdArray::from_vec(&[values.len()], values).expect("one dimension"));
            }
            let columns = rows[0].len();
            if rows.len() != items.len() || rows.iter().any(|row| row.len() != columns) {
                return unsupported("an array from lists of several lengths or depths");
            }
            if rows.len().saturating_mul(columns) > limit {
                return unsupported(
                    "an array from nested lists with more elements than the pickle has bytes",
                );
            }
            let mut values = Vec::with_capacity(rows.len() * columns);
            for row in rows {
                for &item in row {
                    match number(pickle, item)? {
                        Some(value) => values.push(value),
                        None => return not_ported(item),
                    }
                }
            }
            Ok(NdArray::from_vec(&[items.len(), columns], values).expect("rows of one length"))
        }
        _ => match number(pickle, id)? {
            Some(value) => Ok(NdArray::from_vec(&[], vec![value]).expect("one element")),
            None => unsupported(format!("an array from a {}", pickle.type_name(id))),
        },
    }
}

/// Returns the two axes of the grid of a state: the items of a tuple or a list, or the
/// rows of an array. The number of axes is checked before any of them is converted, as
/// `LinearGridInterpolator.__init__` asks for `len(grid)` first.
fn grid_axes(
    pickle: &Pickle<'_>,
    grid: Id,
    limit: usize,
) -> Result<[NdArray<f64>; 2], GridInterpolatorError> {
    let node = pickle.node(grid);
    let dimensions = match node {
        Node::Tuple(items) | Node::List(items) => items.len(),
        Node::Array(array) => match array.shape().first() {
            Some(&rows) => rows,
            None => {
                return Err(pickle::raised::<()>("TypeError", "len() of unsized object")
                    .expect_err("an error")
                    .into());
            }
        },
        // `len()` of a dtype is the number of its fields.
        Node::Dtype(_) => 0,
        Node::Str(text) => text.iter().filter(|&&byte| byte & 0xc0 != 0x80).count(),
        Node::Bytes(bytes) | Node::ByteArray(bytes) => bytes.len(),
        // Equal keys and elements are one in Python and are not merged here.
        Node::Set(items) | Node::FrozenSet(items) if items.len() <= 1 => items.len(),
        Node::Dict(items) if items.len() <= 1 => items.len(),
        Node::Dict(_) | Node::Set(_) | Node::FrozenSet(_) => {
            return unsupported(format!(
                "a grid that is a {} of several items",
                pickle.type_name(grid)
            ));
        }
        Node::None
        | Node::Bool(_)
        | Node::Int(_)
        | Node::Long(_)
        | Node::Float(_)
        | Node::Global(_)
        | Node::Instance(_) => {
            return Err(GridInterpolatorError::GridWithoutLength {
                type_name: pickle.type_name(grid),
            });
        }
    };
    if dimensions != 2 {
        return Err(GridInterpolatorError::GridDimensions { dimensions });
    }
    match node {
        Node::Tuple(items) | Node::List(items) => Ok([
            to_array(pickle, items[0], limit)?,
            to_array(pickle, items[1], limit)?,
        ]),
        Node::Array(array) => {
            let values = pickle.array_values(array)?;
            let row_shape = &array.shape()[1..];
            let (first, second) = values.split_at(values.len() / 2);
            let row = |values: &[f64]| {
                NdArray::from_vec(row_shape, values.to_vec()).expect("a row of the array")
            };
            Ok([row(first), row(second)])
        }
        // The items of bytes are integers: each axis is an array without dimensions.
        Node::Bytes(bytes) | Node::ByteArray(bytes) => {
            let axis = |byte: u8| NdArray::from_vec(&[], vec![f64::from(byte)]).expect("one");
            Ok([axis(bytes[0]), axis(bytes[1])])
        }
        _ => unsupported(format!(
            "a grid that is a {} of two items",
            pickle.type_name(grid)
        )),
    }
}

/// Returns the number both backends of the reference store at points outside the grid
/// for a fill value that is a Python number, `None` for another object.
fn number_fill(pickle: &Pickle<'_>, id: Id) -> Result<Option<f64>, GridInterpolatorError> {
    // Integers above 2^53 round to the nearest double, as numpy stores them in the result.
    #[allow(clippy::cast_precision_loss)]
    Ok(Some(match pickle.node(id) {
        Node::Float(value) => *value,
        Node::Int(value) => *value as f64,
        Node::Bool(value) => f64::from(u8::from(*value)),
        // Up to 2^64 - 1 numpy takes the integer for an uint64.
        Node::Long(bytes) => match pickle::long_to_i128(bytes) {
            Some(value) if (0..=i128::from(u64::MAX)).contains(&value) => value as f64,
            _ => {
                return unsupported(
                    "a fill value that is an integer beyond 64 bits (the numpy backend of \
                     the reference stores it, its scipy backend raises ValueError)",
                );
            }
        },
        _ => return Ok(None),
    }))
}

/// Returns the number both backends of the reference store at points outside the grid
/// for a fill value that is an array of one element.
fn array_fill(pickle: &Pickle<'_>, array: &PickledArray<'_>) -> Result<f64, GridInterpolatorError> {
    if array.is_complex() {
        return unsupported(
            "a fill value that is a complex array (the two backends of the reference differ)",
        );
    }
    Ok(pickle.array_values(array)?[0])
}

/// Returns the fill value of a state as the number both backends of the reference store
/// at points outside the grid.
fn fill_value(pickle: &Pickle<'_>, state: Id) -> Result<Option<f64>, GridInterpolatorError> {
    let Some(fill_value) = pickle.get(state, "fill_value") else {
        return Ok(None);
    };
    Ok(match pickle.node(fill_value) {
        Node::None => None,
        // A sequence of one number is stored like the number by both backends.
        Node::Tuple(items) | Node::List(items) => match items[..] {
            [item] => match (pickle.node(item), number_fill(pickle, item)?) {
                // numpy reads an array without dimensions in a sequence like its number.
                (Node::Array(array), _) if array.shape().is_empty() => {
                    Some(array_fill(pickle, array)?)
                }
                (_, Some(value)) => Some(value),
                (_, None) => {
                    return unsupported(format!(
                        "a fill value that is a {} of a {} (the two backends of the \
                         reference differ or raise)",
                        pickle.type_name(fill_value),
                        pickle.type_name(item)
                    ));
                }
            },
            _ => {
                return unsupported(format!(
                    "a fill value that is a {} of {} items (the reference assigns the items \
                     to the points outside the grid, which raises unless there are as many \
                     of these points)",
                    pickle.type_name(fill_value),
                    items.len()
                ));
            }
        },
        Node::Array(array) if array.len() == 1 && array.shape().len() <= 1 => {
            Some(array_fill(pickle, array)?)
        }
        Node::Array(_) => {
            return unsupported(
                "a fill value that is an array of another shape than () or (1,) (the \
                 reference raises when it is used)",
            );
        }
        _ => match number_fill(pickle, fill_value)? {
            Some(value) => Some(value),
            None => {
                return unsupported(format!(
                    "a fill value that is a {} (the two backends of the reference differ)",
                    pickle.type_name(fill_value)
                ));
            }
        },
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
/// (`_grid`, `_values`, `fill_value`). Arrays of every dtype of a number are converted
/// to float64 as numpy does it: a complex number to its real part, an x87 long double
/// rounded to the nearest double. The fill value is `None`, a number (an integer from
/// `-2**63` to `2**64 - 1`), an array of one number of the shape `()` or `(1,)`, or a
/// list or tuple of one such number or of one array of the shape `()`.
///
/// # Errors
///
/// The exceptions of the reference, with their classes and messages:
/// `pickle.UnpicklingError` for another object in the pickle, for a pickle that is not an
/// interpolator, for another method than `linear` and for `bounds_error=True`; the
/// exceptions of Python's unpickler and of numpy for data that is cut off, no pickle or
/// an array or dtype state numpy rejects; the `ValueError`s of
/// [`LinearGridInterpolator::new`]; `KeyError` for a state without grid or values.
///
/// [`PickleError::Unsupported`] (class name `NotImplementedError`) is not an exception
/// of the reference: it stands for a pickle that Python reads further than this reader
/// does (see the module `pickle` of this crate), and for a state with objects the
/// reader does not convert: a method that is neither a string nor an integer, a fill
/// value of another kind than above (there the two backends of the reference differ or
/// raise, or a sequence of several items fits only as many points outside), a grid that
/// is a string of two characters, lists nested deeper than a table or of several lengths
/// or with items that are arrays or strings, a list that names its rows so often that
/// the table has more elements than the pickle has bytes. A lone surrogate in a method,
/// which Python keeps in its message, is written as its escape `\udXXX`.
pub fn load_grid_interpolator(
    pickled: &[u8],
) -> Result<LinearGridInterpolator, GridInterpolatorError> {
    interpolator_of(pickle::load(pickled)?, pickled.len())
}

/// [`load_grid_interpolator`] of a file opened by its path (`load_grid_interpolator(path)`,
/// which reads through a `BufferedReader`): `pickled` holds the bytes of the file.
///
/// # Errors
///
/// Those of [`load_grid_interpolator`], and [`PickleError::Unsupported`] where Python's
/// outcome may differ, by two rules of the requested count against the bytes available
/// (see the module `pickle` of this crate): an argument or a line that the buffer holds
/// only in part (a frame that ends before it), and a count of at least 131072 bytes, of
/// an argument or of a bytes object, that is more than the file still holds.
pub fn load_grid_interpolator_file(
    pickled: &[u8],
) -> Result<LinearGridInterpolator, GridInterpolatorError> {
    interpolator_of(pickle::load_file(pickled)?, pickled.len())
}

/// The interpolator of a loaded pickle of `size` bytes.
fn interpolator_of(
    pickle: pickle::Pickle<'_>,
    size: usize,
) -> Result<LinearGridInterpolator, GridInterpolatorError> {
    let Node::Instance(state) = pickle.node(pickle.root()) else {
        return Err(GridInterpolatorError::NotAnInterpolator);
    };
    let Some(state) = *state else {
        return Err(GridInterpolatorError::MissingState);
    };
    match pickle.node(state) {
        Node::Dict(_) => {}
        // The message names a class otherwise than an object.
        Node::Global(_) => return Err(pickle.no_attribute(state, "get").into()),
        _ => {
            return Err(GridInterpolatorError::StateWithoutGet {
                type_name: pickle.type_name(state),
            });
        }
    }
    let method = match pickle
        .get(state, "method")
        .map(|method| pickle.node(method))
    {
        Some(Node::Str(method)) if *method == b"linear" => None,
        // A lone surrogate is written as its escape, see `pickle::escaped_text`.
        Some(Node::Str(method)) => Some(pickle::escaped_text(method)),
        Some(Node::Int(method)) => Some(method.to_string()),
        Some(Node::Long(method)) => Some(pickle::long_to_decimal(method)?),
        Some(Node::Bool(method)) => Some(if *method { "True" } else { "False" }.to_owned()),
        Some(Node::None) | None => Some("None".to_owned()),
        Some(_) => {
            return unsupported("a method that is neither a string nor an integer");
        }
    };
    if let Some(method) = method {
        return Err(GridInterpolatorError::UnsupportedMethod(method));
    }
    if let Some(bounds_error) = pickle.get(state, "bounds_error")
        && pickle.is_true(bounds_error)?
    {
        return Err(GridInterpolatorError::BoundsError);
    }
    let grid = pickle
        .get(state, "_grid")
        .ok_or(GridInterpolatorError::MissingKey("_grid"))?;
    let values = pickle
        .get(state, "_values")
        .ok_or(GridInterpolatorError::MissingKey("_values"))?;
    // `LinearGridInterpolator.__init__` asks for the length of the grid first, then
    // converts the axes and the values and then checks them. The reference only looks
    // at the fill value when a point lies outside.
    let axes = grid_axes(&pickle, grid, size)?;
    let values = to_array(&pickle, values, size)?;
    let table = LinearGridInterpolator::new(&axes, &values, None)?;
    Ok(LinearGridInterpolator {
        fill_value: fill_value(&pickle, state)?,
        ..table
    })
}
