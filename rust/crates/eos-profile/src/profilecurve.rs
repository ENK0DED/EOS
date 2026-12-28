//! One-dimensional curves of device profiles (`profilecurve.py`).
//!
//! A curve is a list of strictly increasing breakpoints `x` with one value `y` each. It
//! is read between its breakpoints by a [`CurveInterpolation`] and beyond them by an
//! [`OutOfRangeBehavior`]. [`reference_curve_lookup`] is the slow reading that defines
//! the semantics, [`PrecomputedCurve`] the runtime form with segment coefficients.

use std::sync::{Arc, OnceLock};

use eos_numeric::py;
use eos_pydantic::value::{EnumClass, EnumKind, EnumMember, Value};

use crate::Error;

/// Interpolation strategy of a one-dimensional curve (`class CurveInterpolation(str, Enum)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum CurveInterpolation {
    /// `linear`: interpolate linearly between neighbouring breakpoints.
    Linear,
    /// `nearest`: the value of the nearest breakpoint; halfway takes the lower one.
    Nearest,
    /// `none`: only exact breakpoints yield a value.
    None,
}

/// Behavior when a query lies outside the axis range (`class OutOfRangeBehavior(str, Enum)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum OutOfRangeBehavior {
    /// `clamp_to_nearest`: the value at the nearest edge.
    ClampToNearest,
    /// `reject`: no value.
    Reject,
}

impl CurveInterpolation {
    /// The members in the order of the class.
    pub const ALL: [Self; 3] = [Self::Linear, Self::Nearest, Self::None];

    /// The value of the member.
    #[must_use]
    pub fn value(self) -> &'static str {
        match self {
            Self::Linear => "linear",
            Self::Nearest => "nearest",
            Self::None => "none",
        }
    }

    /// `CurveInterpolation(value)`; `None` where Python raises `ValueError`.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|member| member.value() == value)
    }

    /// The class as `eos-pydantic` declares it.
    pub fn class() -> &'static Arc<EnumClass> {
        static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
        CLASS.get_or_init(|| {
            EnumClass::new(
                "CurveInterpolation",
                EnumKind::StrMixin,
                vec![
                    ("LINEAR", Value::Str("linear".into())),
                    ("NEAREST", Value::Str("nearest".into())),
                    ("NONE", Value::Str("none".into())),
                ],
            )
        })
    }

    /// The member as a value of `eos-pydantic`.
    #[must_use]
    pub fn member(self) -> Value {
        member_value(Self::class(), self as usize)
    }
}

impl OutOfRangeBehavior {
    /// The members in the order of the class.
    pub const ALL: [Self; 2] = [Self::ClampToNearest, Self::Reject];

    /// The value of the member.
    #[must_use]
    pub fn value(self) -> &'static str {
        match self {
            Self::ClampToNearest => "clamp_to_nearest",
            Self::Reject => "reject",
        }
    }

    /// `OutOfRangeBehavior(value)`; `None` where Python raises `ValueError`.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|member| member.value() == value)
    }

    /// The class as `eos-pydantic` declares it.
    pub fn class() -> &'static Arc<EnumClass> {
        static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
        CLASS.get_or_init(|| {
            EnumClass::new(
                "OutOfRangeBehavior",
                EnumKind::StrMixin,
                vec![
                    ("CLAMP_TO_NEAREST", Value::Str("clamp_to_nearest".into())),
                    ("REJECT", Value::Str("reject".into())),
                ],
            )
        })
    }

    /// The member as a value of `eos-pydantic`.
    #[must_use]
    pub fn member(self) -> Value {
        member_value(Self::class(), self as usize)
    }
}

/// The member at `index` of `class`.
pub(crate) fn member_value(class: &Arc<EnumClass>, index: usize) -> Value {
    Value::Enum(EnumMember {
        class: Arc::clone(class),
        index,
    })
}

/// `IndexError` of a sequence index out of range.
fn index_error(sequence: &str) -> Error {
    Error::index(format!("{sequence} index out of range"))
}

/// `sequence[index]` of Python: negative indexes count from the end.
pub(crate) fn py_item(values: &[f64], index: isize, sequence: &str) -> Result<f64, Error> {
    let len = isize::try_from(values.len()).map_err(|_| index_error(sequence))?;
    let position = if index < 0 { index + len } else { index };
    usize::try_from(position)
        .ok()
        .and_then(|position| values.get(position).copied())
        .ok_or_else(|| index_error(sequence))
}

/// `bisect.bisect_left(values, query)`.
pub(crate) fn bisect_left(values: &[f64], query: f64) -> usize {
    let (mut low, mut high) = (0, values.len());
    while low < high {
        let middle = usize::midpoint(low, high);
        if values[middle] < query {
            low = middle + 1;
        } else {
            high = middle;
        }
    }
    low
}

/// `bisect.bisect_right(values, query)`.
pub(crate) fn bisect_right(values: &[f64], query: f64) -> usize {
    let (mut low, mut high) = (0, values.len());
    while low < high {
        let middle = usize::midpoint(low, high);
        if query < values[middle] {
            high = middle;
        } else {
            low = middle + 1;
        }
    }
    low
}

/// `validate_curve_points`: strictly increasing breakpoints and one value each.
///
/// # Errors
///
/// `ValueError` `{x_name} breakpoints must be strictly increasing` (a NaN never fails
/// this test) or `{x_name} and {y_name} must contain the same number of values`.
pub fn validate_curve_points(
    x: &[f64],
    y: &[f64],
    x_name: &str,
    y_name: &str,
) -> Result<(), Error> {
    if x.windows(2).any(|pair| pair[1] <= pair[0]) {
        return Err(Error::value(format!(
            "{x_name} breakpoints must be strictly increasing"
        )));
    }
    if x.len() != y.len() {
        return Err(Error::value(format!(
            "{x_name} and {y_name} must contain the same number of values"
        )));
    }
    Ok(())
}

/// `reference_curve_lookup`: the value of a curve at `query`, the slow reference reading.
///
/// `x` and `y` are Python lists here, so a missing item raises `IndexError` `list index
/// out of range`, and a linear segment of zero width that holds the query raises
/// `ZeroDivisionError`.
///
/// # Errors
///
/// `IndexError` for an empty `x` or a `y` shorter than needed, `ZeroDivisionError` as
/// above.
pub fn reference_curve_lookup(
    x: &[f64],
    y: &[f64],
    interpolation: CurveInterpolation,
    out_of_range_behavior: OutOfRangeBehavior,
    query: f64,
) -> Result<Option<f64>, Error> {
    let first = py_item(x, 0, "list")?;
    let below = query < first;
    if below || query > py_item(x, -1, "list")? {
        if out_of_range_behavior == OutOfRangeBehavior::Reject {
            return Ok(None);
        }
        return py_item(y, if below { 0 } else { -1 }, "list").map(Some);
    }
    match interpolation {
        CurveInterpolation::None => match x.iter().position(|&value| value == query) {
            Some(index) => py_item(y, signed(index), "list").map(Some),
            None => Ok(None),
        },
        CurveInterpolation::Nearest => {
            // min(range(len(x)), key=...): the first strict minimum; NaN is never less.
            let mut best = 0;
            let mut best_key = (x[0] - query).abs();
            for (index, &value) in x.iter().enumerate().skip(1) {
                let key = (value - query).abs();
                if key < best_key {
                    best = index;
                    best_key = key;
                }
            }
            py_item(y, signed(best), "list").map(Some)
        }
        CurveInterpolation::Linear => {
            for index in 0..x.len() - 1 {
                let (lower, upper) = (x[index], x[index + 1]);
                if lower <= query && query <= upper {
                    let fraction = py::true_div(query - lower, upper - lower)?;
                    let start = py_item(y, signed(index), "list")?;
                    let end = py_item(y, signed(index + 1), "list")?;
                    return Ok(Some(start + (end - start) * fraction));
                }
            }
            py_item(y, -1, "list").map(Some)
        }
    }
}

/// An index of a slice as a Python index.
pub(crate) fn signed(index: usize) -> isize {
    isize::try_from(index).unwrap_or(isize::MAX)
}

/// Immutable runtime form of a one-dimensional curve (`@dataclass(frozen=True)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PrecomputedCurve {
    /// Strictly increasing breakpoints.
    pub x: Vec<f64>,
    /// Values at the breakpoints.
    pub y: Vec<f64>,
    /// Interpolation between breakpoints.
    pub interpolation: CurveInterpolation,
    /// Behavior outside the breakpoints.
    pub out_of_range_behavior: OutOfRangeBehavior,
    /// Slope of each linear segment.
    pub slopes: Vec<f64>,
    /// Intercept of each linear segment.
    pub intercepts: Vec<f64>,
    /// Midpoints between neighbouring breakpoints.
    pub midpoints: Vec<f64>,
}

impl PrecomputedCurve {
    /// `PrecomputedCurve.from_points`: the lookup data of breakpoints and values.
    ///
    /// # Errors
    ///
    /// `ValueError` `a curve needs at least two breakpoints`, or one of
    /// [`validate_curve_points`] with the names `x` and `y`.
    pub fn from_points(
        x: &[f64],
        y: &[f64],
        interpolation: CurveInterpolation,
        out_of_range_behavior: OutOfRangeBehavior,
    ) -> Result<Self, Error> {
        if x.len() < 2 {
            return Err(Error::value("a curve needs at least two breakpoints"));
        }
        validate_curve_points(x, y, "x", "y")?;
        let segments = x.len() - 1;
        let mut slopes = Vec::with_capacity(segments);
        for i in 0..segments {
            slopes.push(py::true_div(y[i + 1] - y[i], x[i + 1] - x[i])?);
        }
        let intercepts = (0..segments).map(|i| y[i] - slopes[i] * x[i]).collect();
        let midpoints = (0..segments).map(|i| (x[i] + x[i + 1]) / 2.0).collect();
        Ok(Self {
            x: x.to_vec(),
            y: y.to_vec(),
            interpolation,
            out_of_range_behavior,
            slopes,
            intercepts,
            midpoints,
        })
    }

    /// `PrecomputedCurve.with_efficiency_at`: the losses fitted to a single efficiency at
    /// `reference`, a C-rate or load fraction.
    ///
    /// The losses are scaled, which keeps their relative shape. A reference without losses
    /// gives no factor; then, and when the fit would give an efficiency of zero or less, the
    /// curve is the constant.
    ///
    /// # Errors
    ///
    /// `ValueError` `efficiency must be in (0, 1]` and those of [`PrecomputedCurve::lookup`].
    pub fn with_efficiency_at(&self, reference: f64, efficiency: f64) -> Result<Self, Error> {
        if !(0.0 < efficiency && efficiency <= 1.0) {
            return Err(Error::value("efficiency must be in (0, 1]"));
        }
        let base = self.lookup(reference)?;
        if reference > 0.0
            && let Some(base) = base
            && 0.0 < base
            && base < 1.0
        {
            let factor = (1.0 - efficiency) / (1.0 - base);
            let values: Vec<f64> = self.y.iter().map(|y| 1.0 - factor * (1.0 - y)).collect();
            if values.iter().all(|&value| 0.0 < value && value <= 1.0) {
                return Self::from_points(
                    &self.x,
                    &values,
                    self.interpolation,
                    self.out_of_range_behavior,
                );
            }
        }
        Self::from_points(
            &[0.0, 1.0],
            &[efficiency, efficiency],
            CurveInterpolation::Linear,
            OutOfRangeBehavior::ClampToNearest,
        )
    }

    /// `PrecomputedCurve.lookup`: the value at `query`.
    ///
    /// # Errors
    ///
    /// `IndexError` `tuple index out of range` where the reference reads past its
    /// segments: a NaN query of a linear curve.
    pub fn lookup(&self, query: f64) -> Result<Option<f64>, Error> {
        let first = py_item(&self.x, 0, "tuple")?;
        let last = py_item(&self.x, -1, "tuple")?;
        if query < first {
            if self.out_of_range_behavior == OutOfRangeBehavior::Reject {
                return Ok(None);
            }
            return py_item(&self.y, 0, "tuple").map(Some);
        }
        if query > last {
            if self.out_of_range_behavior == OutOfRangeBehavior::Reject {
                return Ok(None);
            }
            return py_item(&self.y, -1, "tuple").map(Some);
        }
        match self.interpolation {
            CurveInterpolation::None => {
                let index = bisect_left(&self.x, query);
                if index < self.x.len() && self.x[index] == query {
                    return py_item(&self.y, signed(index), "tuple").map(Some);
                }
                Ok(None)
            }
            CurveInterpolation::Nearest => {
                let index = bisect_left(&self.midpoints, query);
                py_item(&self.y, signed(index), "tuple").map(Some)
            }
            CurveInterpolation::Linear => {
                if query == last {
                    return py_item(&self.y, -1, "tuple").map(Some);
                }
                let index = signed(bisect_right(&self.x, query)) - 1;
                let slope = py_item(&self.slopes, index, "tuple")?;
                let intercept = py_item(&self.intercepts, index, "tuple")?;
                Ok(Some(slope * query + intercept))
            }
        }
    }
}
