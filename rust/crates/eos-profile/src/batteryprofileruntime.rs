//! Runtime form of a battery profile and the algorithms that build it
//! (`batteryprofileruntime.py`).
//!
//! [`compile_battery_profile`] resamples both limit maps of a document onto dense,
//! uniform grids and precomputes the efficiency curves. The `reference_*` functions are
//! the slow per-query interpolation the precomputation is built from.

use std::sync::{Arc, OnceLock};

use eos_numeric::{CreateError, MEMORY_BOUND, NdArray, py};
use eos_pydantic::value::{EnumClass, EnumKind, Int, Value};

use crate::Error;
use crate::batteryprofile::{BatteryDocument, EfficiencyCurveDocument};
use crate::profilecurve::{
    OutOfRangeBehavior, PrecomputedCurve, member_value, reference_curve_lookup,
};

/// Strategy to interpolate between grid points of a limit map (`class Interpolation(str, Enum)`).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Interpolation {
    /// `bilinear`: linearly along both axes.
    Bilinear,
    /// `nearest`: the nearest grid point.
    Nearest,
    /// `none`: only exact grid points yield a value.
    None,
}

impl Interpolation {
    /// The members in the order of the class.
    pub const ALL: [Self; 3] = [Self::Bilinear, Self::Nearest, Self::None];

    /// The value of the member.
    #[must_use]
    pub fn value(self) -> &'static str {
        match self {
            Self::Bilinear => "bilinear",
            Self::Nearest => "nearest",
            Self::None => "none",
        }
    }

    /// `Interpolation(value)`; `None` where Python raises `ValueError`.
    #[must_use]
    pub fn from_value(value: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|member| member.value() == value)
    }

    /// The class as `eos-pydantic` declares it.
    pub fn class() -> &'static Arc<EnumClass> {
        static CLASS: OnceLock<Arc<EnumClass>> = OnceLock::new();
        CLASS.get_or_init(|| {
            EnumClass::new(
                "Interpolation",
                EnumKind::StrMixin,
                vec![
                    ("BILINEAR", Value::from("bilinear")),
                    ("NEAREST", Value::from("nearest")),
                    ("NONE", Value::from("none")),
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

impl From<CreateError> for Error {
    fn from(error: CreateError) -> Self {
        match error {
            CreateError::TooBig => Self::value(error.to_string()),
            other => Self::Undefined(other.to_string()),
        }
    }
}

// --------------------------------------------------------------------------------------
// Precomputed runtime objects
// --------------------------------------------------------------------------------------

/// A C-rate efficiency curve (`class PrecomputedEfficiencyCurve(PrecomputedCurve)`).
#[derive(Debug, Clone, PartialEq)]
pub struct PrecomputedEfficiencyCurve(pub PrecomputedCurve);

impl PrecomputedEfficiencyCurve {
    /// C-rate breakpoints (the property `c_rate`).
    #[must_use]
    pub fn c_rate(&self) -> &[f64] {
        &self.0.x
    }

    /// Efficiency at each breakpoint (the property `efficiency`).
    #[must_use]
    pub fn efficiency(&self) -> &[f64] {
        &self.0.y
    }

    /// `PrecomputedEfficiencyCurve.from_curve` of a validated curve document.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedCurve::from_points`]; none for a validated document.
    pub fn from_curve(curve: &EfficiencyCurveDocument) -> Result<Self, Error> {
        PrecomputedCurve::from_points(
            &curve.c_rate,
            &curve.efficiency,
            curve.interpolation,
            curve.out_of_range_behavior,
        )
        .map(Self)
    }

    /// `lookup` of the curve.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedCurve::lookup`].
    pub fn lookup(&self, query: f64) -> Result<Option<f64>, Error> {
        self.0.lookup(query)
    }
}

/// The grid of a limit map: a numpy array of float64 with its read-only mark.
///
/// The maps of [`precompute_limit_maps`] hold read-only grids (`setflags(write=False)`):
/// a compiled profile is cached and shared. A grid gives mutable access only while it is
/// writeable.
#[derive(Debug, Clone, PartialEq)]
pub struct LimitGrid {
    array: NdArray<f64>,
    read_only: bool,
}

impl LimitGrid {
    /// A grid with numpy's `writeable` flag unset (`read_only`) or set.
    #[must_use]
    pub fn new(array: NdArray<f64>, read_only: bool) -> Self {
        Self { array, read_only }
    }

    /// The array, for reading.
    #[must_use]
    pub fn array(&self) -> &NdArray<f64> {
        &self.array
    }

    /// Whether the grid is read-only (`not grid.flags.writeable`).
    #[must_use]
    pub fn is_read_only(&self) -> bool {
        self.read_only
    }

    /// `grid.setflags(write=False)`.
    pub fn set_read_only(&mut self) {
        self.read_only = true;
    }

    /// `grid[row, column] = value`, negative indexes counting from the end.
    ///
    /// # Errors
    ///
    /// `ValueError` `assignment destination is read-only` before the indexes are
    /// checked, numpy's `IndexError` of an index beyond an axis, `Error::Undefined` for an
    /// array that is not 2-D.
    pub fn set(&mut self, row: i64, column: i64, value: f64) -> Result<(), Error> {
        if self.read_only {
            return Err(Error::value("assignment destination is read-only"));
        }
        let [rows, columns] = *self.array.shape() else {
            return Err(Error::Undefined(format!(
                "a limit map grid of {} dimensions, not 2",
                self.array.shape().len()
            )));
        };
        let row = axis_position(row, 0, rows)?;
        let column = axis_position(column, 1, columns)?;
        self.array.as_mut_slice()[row * columns + column] = value;
        Ok(())
    }
}

/// Dense, uniformly spaced lookup table of one direction
/// (`@dataclass(frozen=True) PrecomputedChargeDischargeLimitMap`).
#[derive(Debug, Clone, PartialEq)]
pub struct PrecomputedChargeDischargeLimitMap {
    /// The grid, indexed `grid[temp_index, soc_index]`.
    pub grid: LimitGrid,
    /// Lowest temperature of the grid [degC].
    pub t_min: f64,
    /// Temperature spacing of the rows [degC].
    pub t_step: f64,
    /// Lowest SOC of the grid [%].
    pub s_min: f64,
    /// SOC spacing of the columns [%].
    pub s_step: f64,
    /// Number of temperature rows.
    pub n_temp: i64,
    /// Number of SOC columns.
    pub n_soc: i64,
    /// Value of queries outside the grid bounds; `None` yields `None`.
    pub fill: Option<f64>,
    /// Lowest temperature the direction is allowed at (inclusive).
    pub allowed_min_deg_c: Option<f64>,
    /// Highest temperature the direction is allowed at (inclusive).
    pub allowed_max_deg_c: Option<f64>,
    /// Queries outside the grid take its nearest edge instead of `fill`.
    pub clamp: bool,
    /// The limits by exact (temperature, SOC) breakpoint of a profile without
    /// interpolation, the items of the mapping in its order; `None` reads the grid.
    pub points: Option<Vec<((f64, f64), f64)>>,
}

/// `IndexError` of numpy for an index out of an axis.
fn axis_error(index: i64, axis: usize, size: usize) -> Error {
    Error::index(format!(
        "index {index} is out of bounds for axis {axis} with size {size}"
    ))
}

/// The position of a numpy index (negative counts from the end) on an axis.
fn axis_position(index: i64, axis: usize, size: usize) -> Result<usize, Error> {
    let size_signed = i64::try_from(size).unwrap_or(i64::MAX);
    let position = if index < 0 {
        index + size_signed
    } else {
        index
    };
    if (0..size_signed).contains(&position) {
        usize::try_from(position).map_err(|_| axis_error(index, axis, size))
    } else {
        Err(axis_error(index, axis, size))
    }
}

/// `int(round(x))` of a Python float, as far as numpy indexing tells such ints apart.
#[derive(Debug, Clone, Copy)]
enum RoundedIndex {
    /// An int of 64 bits.
    Fits(i64),
    /// `2**63 <= i < 2**64`: numpy raises `OverflowError` when it converts the index.
    Overflow,
    /// Any other int beyond 64 bits: numpy raises the `IndexError` of an invalid index.
    Invalid,
}

/// The largest `npy_intp` plus one as a float: 2^63.
const TWO_POW_63: f64 = 9_223_372_036_854_775_808.0;

/// `int(round(x))` of a Python float.
///
/// # Errors
///
/// `ValueError` for NaN, `OverflowError` for an infinity (of `round`).
fn py_round(x: f64) -> Result<RoundedIndex, Error> {
    if x.is_nan() {
        return Err(Error::value("cannot convert float NaN to integer"));
    }
    if x.is_infinite() {
        return Err(Error::py(
            "OverflowError",
            "cannot convert float infinity to integer",
        ));
    }
    Ok(match py::round(x) {
        Some(index) => RoundedIndex::Fits(index),
        // Beyond 64 bits a float is an integer already: `round(x) == x`.
        None if (TWO_POW_63..2.0 * TWO_POW_63).contains(&x) => RoundedIndex::Overflow,
        None => RoundedIndex::Invalid,
    })
}

impl RoundedIndex {
    /// The conversion of a Python int of an index tuple to `npy_intp`.
    ///
    /// # Errors
    ///
    /// `OverflowError` `Python int too large to convert to C long` for
    /// `2**63 <= i < 2**64`, `IndexError` `only integers, slices ...` for other ints
    /// beyond 64 bits (numpy 2.4.6).
    fn to_intp(self) -> Result<i64, Error> {
        match self {
            Self::Fits(index) => Ok(index),
            Self::Overflow => Err(long_overflow()),
            Self::Invalid => Err(Error::index(
                "only integers, slices (`:`), ellipsis (`...`), numpy.newaxis (`None`) and \
                 integer or boolean arrays are valid indices",
            )),
        }
    }
}

/// `OverflowError` of a Python int that does not fit a C `long`.
fn long_overflow() -> Error {
    Error::py("OverflowError", "Python int too large to convert to C long")
}

/// `np.rint(x).astype(np.int64)` on x86-64: NaN, infinities and values outside 64 bits
/// become `i64::MIN`.
fn rint_int64(x: f64) -> i64 {
    let rounded = x.round_ties_even();
    #[allow(clippy::cast_possible_truncation)]
    if (-9_223_372_036_854_775_808.0..9_223_372_036_854_775_808.0).contains(&rounded) {
        rounded as i64
    } else {
        i64::MIN
    }
}

/// `float(n - 1)` of a Python int.
#[allow(clippy::cast_precision_loss)]
fn count_minus_one(n: i64) -> f64 {
    (i128::from(n) - 1) as f64
}

impl PrecomputedChargeDischargeLimitMap {
    /// `_allowed`: whether the hard cutoffs allow the direction at the exact temperature.
    fn allowed(&self, temperature_deg_c: f64) -> bool {
        if let Some(low) = self.allowed_min_deg_c
            && temperature_deg_c < low
        {
            return false;
        }
        if let Some(high) = self.allowed_max_deg_c
            && temperature_deg_c > high
        {
            return false;
        }
        true
    }

    /// The upper temperature and SOC of the grid: `t_min + (n_temp - 1) * t_step`, ...
    fn maxima(&self) -> (f64, f64) {
        (
            self.t_min + count_minus_one(self.n_temp) * self.t_step,
            self.s_min + count_minus_one(self.n_soc) * self.s_step,
        )
    }

    /// The rows and columns of the grid.
    fn grid_shape(&self) -> Result<(usize, usize), Error> {
        match self.grid.array().shape() {
            [rows, columns] => Ok((*rows, *columns)),
            shape => Err(Error::Undefined(format!(
                "a limit map grid of {} dimensions, not 2",
                shape.len()
            ))),
        }
    }

    /// `lookup`: the precomputed limit at an operating point.
    ///
    /// # Errors
    ///
    /// What the reference raises: `ValueError` (NaN) and `OverflowError` (infinity) of
    /// `round`, `ZeroDivisionError` of a zero step, numpy's `OverflowError` and
    /// `IndexError` of a rounded index beyond 64 bits (both indexes are converted before
    /// a bound is checked), numpy's `IndexError` of a grid smaller than its counts.
    /// `Error::Undefined` for a grid that is not 2-D.
    pub fn lookup(&self, temperature_deg_c: f64, soc_percent: f64) -> Result<Option<f64>, Error> {
        if !self.allowed(temperature_deg_c) {
            return Ok(None);
        }
        if let Some(points) = &self.points {
            return Ok(points
                .iter()
                .find(|((t, s), _)| *t == temperature_deg_c && *s == soc_percent)
                .map(|&(_, limit)| limit)
                .or(self.fill));
        }
        let (t_max, s_max) = self.maxima();
        let (mut temperature_deg_c, mut soc_percent) = (temperature_deg_c, soc_percent);
        if self.clamp {
            temperature_deg_c = py::min(py::max(temperature_deg_c, self.t_min), t_max);
            soc_percent = py::min(py::max(soc_percent, self.s_min), s_max);
        }
        if temperature_deg_c < self.t_min
            || temperature_deg_c > t_max
            || soc_percent < self.s_min
            || soc_percent > s_max
        {
            return Ok(self.fill);
        }
        let ti = py_round(py::true_div(temperature_deg_c - self.t_min, self.t_step)?)?;
        let si = py_round(py::true_div(soc_percent - self.s_min, self.s_step)?)?;
        // `grid[ti, si]`: numpy converts both indexes before it checks a bound.
        let (ti, si) = (ti.to_intp()?, si.to_intp()?);
        let (rows, columns) = self.grid_shape()?;
        let row = axis_position(ti, 0, rows)?;
        let column = axis_position(si, 1, columns)?;
        let value = self.grid.array().as_slice()[row * columns + column];
        if value.is_nan() {
            return Ok(self.fill);
        }
        Ok(Some(value))
    }

    /// `lookup_many`: the limits of many operating points, NaN for no limit.
    ///
    /// Ported for 1-D arrays of equal length, which is what the callers pass.
    ///
    /// # Errors
    ///
    /// `OverflowError` of a count of `i64::MIN`, whose `n - 1` is no int64 (the
    /// temperature count first); numpy's `IndexError` of a grid smaller than its counts
    /// (all temperature indexes are checked before the SOC indexes). `Error::Undefined`
    /// for arrays of different lengths (numpy broadcasts or raises) or a grid that is not
    /// 2-D.
    pub fn lookup_many(&self, temperatures: &[f64], socs: &[f64]) -> Result<Vec<f64>, Error> {
        if temperatures.len() != socs.len() {
            return Err(Error::Undefined(
                "lookup_many of arrays of different lengths is not ported".into(),
            ));
        }
        if self.points.is_some() {
            return temperatures
                .iter()
                .zip(socs)
                .map(|(&t, &s)| Ok(self.lookup(t, s)?.unwrap_or(f64::NAN)))
                .collect();
        }
        let (t_max, s_max) = self.maxima();
        let in_bounds: Vec<bool> = temperatures
            .iter()
            .zip(socs)
            .map(|(&t, &s)| {
                if self.clamp {
                    t.is_finite() && s.is_finite()
                } else {
                    t >= self.t_min && t <= t_max && s >= self.s_min && s <= s_max
                }
            })
            .collect();
        // np.clip(int64 array, 0, n - 1): maximum with 0 first, then minimum with n - 1.
        // The Python int n - 1 becomes an int64 first, also for an empty array.
        let upper = |n: i64| n.checked_sub(1).ok_or_else(long_overflow);
        let clip = |index: i64, upper: i64| index.max(0).min(upper);
        let t_upper = upper(self.n_temp)?;
        let ti: Vec<i64> = temperatures
            .iter()
            .map(|&t| clip(rint_int64((t - self.t_min) / self.t_step), t_upper))
            .collect();
        let s_upper = upper(self.n_soc)?;
        let si: Vec<i64> = socs
            .iter()
            .map(|&s| clip(rint_int64((s - self.s_min) / self.s_step), s_upper))
            .collect();
        let (rows, columns) = self.grid_shape()?;
        let selected: Vec<usize> = (0..in_bounds.len()).filter(|&i| in_bounds[i]).collect();
        let mut row_positions = Vec::with_capacity(selected.len());
        for &i in &selected {
            row_positions.push(axis_position(ti[i], 0, rows)?);
        }
        let mut column_positions = Vec::with_capacity(selected.len());
        for &i in &selected {
            column_positions.push(axis_position(si[i], 1, columns)?);
        }
        let mut out = vec![f64::NAN; temperatures.len()];
        for (k, &i) in selected.iter().enumerate() {
            out[i] = self.grid.array().as_slice()[row_positions[k] * columns + column_positions[k]];
        }
        if let Some(fill) = self.fill {
            for (value, inside) in out.iter_mut().zip(&in_bounds) {
                if !inside {
                    *value = fill;
                }
            }
        }
        if let Some(low) = self.allowed_min_deg_c {
            for (value, &t) in out.iter_mut().zip(temperatures) {
                if t < low {
                    *value = f64::NAN;
                }
            }
        }
        if let Some(high) = self.allowed_max_deg_c {
            for (value, &t) in out.iter_mut().zip(temperatures) {
                if t > high {
                    *value = f64::NAN;
                }
            }
        }
        Ok(out)
    }
}

/// Ready-to-use charge and discharge limits of a battery (`@dataclass(frozen=True) BatteryProfile`).
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryProfile {
    /// Model name of the battery pack.
    pub battery_model: String,
    /// Cell chemistry, if known.
    pub chemistry: Option<String>,
    /// Nominal voltage, if known.
    pub nominal_voltage_v: Option<f64>,
    /// Absolute model charge power limit.
    pub max_charge_power_w: Option<f64>,
    /// Absolute model discharge power limit.
    pub max_discharge_power_w: Option<f64>,
    /// Manufacturer-defined lower SOC limit.
    pub technical_min_soc_percent: f64,
    /// Manufacturer-defined upper SOC limit.
    pub technical_max_soc_percent: f64,
    /// Charge efficiency curve.
    pub charge_efficiency: PrecomputedEfficiencyCurve,
    /// Discharge efficiency curve.
    pub discharge_efficiency: PrecomputedEfficiencyCurve,
    /// Unit of the limit values.
    pub limit_unit: String,
    /// Charge limit map.
    pub charge_map: PrecomputedChargeDischargeLimitMap,
    /// Discharge limit map.
    pub discharge_map: PrecomputedChargeDischargeLimitMap,
    /// Nominal capacity [Wh], `None` for a generic profile.
    pub nominal_capacity_wh: Option<f64>,
    /// Maximum days between two full charges.
    pub full_charge_interval_days: Option<f64>,
    /// Reported SOC from which the battery counts as full [%].
    pub full_charge_detect_percentage: i64,
    /// Fixed capacity [Wh] the C-rates of the efficiency curves refer to, `None` for the
    /// installed one.
    pub efficiency_reference_capacity_wh: Option<Int>,
    /// Whether a single efficiency adjustment scales the losses of the curves.
    pub scale_efficiency_curves: bool,
}

impl BatteryProfile {
    /// `max_charge_crate`: the charge limit, `None` where charging is inhibited.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedChargeDischargeLimitMap::lookup`].
    pub fn max_charge_crate(&self, temperature_deg_c: f64, soc: f64) -> Result<Option<f64>, Error> {
        self.charge_map.lookup(temperature_deg_c, soc)
    }

    /// `max_discharge_crate`: the discharge limit, `None` where discharging is inhibited.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedChargeDischargeLimitMap::lookup`].
    pub fn max_discharge_crate(
        &self,
        temperature_deg_c: f64,
        soc: f64,
    ) -> Result<Option<f64>, Error> {
        self.discharge_map.lookup(temperature_deg_c, soc)
    }

    /// `charge_efficiency_at`: the charge efficiency at `abs(c_rate)`.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedCurve::lookup`].
    pub fn charge_efficiency_at(&self, c_rate: f64) -> Result<Option<f64>, Error> {
        self.charge_efficiency.lookup(c_rate.abs())
    }

    /// `discharge_efficiency_at`: the discharge efficiency at `abs(c_rate)`.
    ///
    /// # Errors
    ///
    /// Those of [`PrecomputedCurve::lookup`].
    pub fn discharge_efficiency_at(&self, c_rate: f64) -> Result<Option<f64>, Error> {
        self.discharge_efficiency.lookup(c_rate.abs())
    }
}

// --------------------------------------------------------------------------------------
// Reference implementation (slow, per query)
// --------------------------------------------------------------------------------------

/// `reference_efficiency_lookup`: the efficiency of a curve document at a C-rate.
///
/// # Errors
///
/// Those of [`reference_curve_lookup`]; none for a validated document.
pub fn reference_efficiency_lookup(
    curve: &EfficiencyCurveDocument,
    c_rate: f64,
) -> Result<Option<f64>, Error> {
    reference_curve_lookup(
        &curve.c_rate,
        &curve.efficiency,
        curve.interpolation,
        curve.out_of_range_behavior,
        c_rate,
    )
}

/// `IndexError` of a Python list.
fn list_index_error() -> Error {
    Error::index("list index out of range")
}

/// `_bracket`: `(i_low, i_high, fraction)` of `x` along a strictly increasing axis.
///
/// # Errors
///
/// `IndexError` of an empty axis, `ZeroDivisionError` of two equal neighbours that hold `x`.
pub fn bracket(axis: &[f64], x: f64) -> Result<(usize, usize, f64), Error> {
    let (Some(&first), Some(&last)) = (axis.first(), axis.last()) else {
        return Err(list_index_error());
    };
    let end = axis.len() - 1;
    if x <= first {
        return Ok((0, 0, 0.0));
    }
    if x >= last {
        return Ok((end, end, 0.0));
    }
    for i in 0..end {
        if axis[i] <= x && x <= axis[i + 1] {
            let fraction = py::true_div(x - axis[i], axis[i + 1] - axis[i])?;
            return Ok((i, i + 1, fraction));
        }
    }
    Ok((end, end, 0.0))
}

/// `min(range(len(axis)), key=lambda i: abs(axis[i] - x))`: the first strict minimum.
///
/// # Errors
///
/// `ValueError` `min() iterable argument is empty` of an empty axis.
fn nearest_index(axis: &[f64], x: f64) -> Result<usize, Error> {
    let Some(first) = axis.first() else {
        return Err(Error::value("min() iterable argument is empty"));
    };
    let mut best = 0;
    let mut best_key = (first - x).abs();
    for (index, &value) in axis.iter().enumerate().skip(1) {
        let key = (value - x).abs();
        if key < best_key {
            best = index;
            best_key = key;
        }
    }
    Ok(best)
}

/// `axis[0]` and `axis[-1]` of a Python list.
fn ends(axis: &[f64]) -> Result<(f64, f64), Error> {
    match (axis.first(), axis.last()) {
        (Some(&first), Some(&last)) => Ok((first, last)),
        _ => Err(list_index_error()),
    }
}

/// `grid[row][column]` of nested Python lists.
fn grid_item(grid: &[Vec<f64>], row: usize, column: usize) -> Result<f64, Error> {
    grid.get(row)
        .and_then(|values| values.get(column))
        .copied()
        .ok_or_else(list_index_error)
}

/// `reference_limit_lookup`: the interpolated value of a limit grid of a document.
///
/// # Errors
///
/// `IndexError` of a grid smaller than the axes, and of an empty axis whose ends REJECT
/// or the bilinear interpolation reads; `ValueError` of `min()` of an empty axis of the
/// nearest neighbour. None for a validated document.
pub fn reference_limit_lookup(
    document: &BatteryDocument,
    grid: &[Vec<f64>],
    temperature_deg_c: f64,
    soc_percent: f64,
) -> Result<Option<f64>, Error> {
    let temps = &document.temperature_deg_c;
    let socs = &document.soc_percent;
    let cutoffs = &document.hard_cutoffs;
    let t_lo = py::min(
        cutoffs.charge_allowed_below_deg_c,
        cutoffs.discharge_allowed_below_deg_c,
    );
    let t_hi = py::max(
        cutoffs.charge_allowed_above_deg_c,
        cutoffs.discharge_allowed_above_deg_c,
    );
    if temperature_deg_c < t_lo || temperature_deg_c > t_hi {
        return Ok(None);
    }
    // The axes are touched only where Python touches them: the ends in the branch of
    // REJECT (the SOC axis only once the temperature is inside), then by the algorithm.
    if document.out_of_range_behavior == OutOfRangeBehavior::Reject {
        let (t_first, t_last) = ends(temps)?;
        if !(t_first <= temperature_deg_c && temperature_deg_c <= t_last) {
            return Ok(None);
        }
        let (s_first, s_last) = ends(socs)?;
        if !(s_first <= soc_percent && soc_percent <= s_last) {
            return Ok(None);
        }
    }
    match document.interpolation {
        Interpolation::Nearest => {
            let ti = nearest_index(temps, temperature_deg_c)?;
            let si = nearest_index(socs, soc_percent)?;
            grid_item(grid, ti, si).map(Some)
        }
        Interpolation::None => {
            let ti = temps.iter().position(|&t| t == temperature_deg_c);
            let si = socs.iter().position(|&s| s == soc_percent);
            match (ti, si) {
                (Some(ti), Some(si)) => grid_item(grid, ti, si).map(Some),
                _ => Ok(None),
            }
        }
        Interpolation::Bilinear => {
            let (t0, t1, tf) = bracket(temps, temperature_deg_c)?;
            let (s0, s1, sf) = bracket(socs, soc_percent)?;
            let (v00, v01) = (grid_item(grid, t0, s0)?, grid_item(grid, t0, s1)?);
            let (v10, v11) = (grid_item(grid, t1, s0)?, grid_item(grid, t1, s1)?);
            let v0 = v00 + (v01 - v00) * sf;
            let v1 = v10 + (v11 - v10) * sf;
            Ok(Some(v0 + (v1 - v0) * tf))
        }
    }
}

/// `reference_max_charge_crate`: the charge limit by per-query interpolation.
///
/// # Errors
///
/// Those of [`reference_limit_lookup`].
pub fn reference_max_charge_crate(
    document: &BatteryDocument,
    temperature_deg_c: f64,
    soc_percent: f64,
) -> Result<Option<f64>, Error> {
    let c = &document.hard_cutoffs;
    if !(c.charge_allowed_below_deg_c <= temperature_deg_c
        && temperature_deg_c <= c.charge_allowed_above_deg_c)
    {
        return Ok(None);
    }
    reference_limit_lookup(
        document,
        &document.charge_limit_crate,
        temperature_deg_c,
        soc_percent,
    )
}

/// `reference_max_discharge_crate`: the discharge limit by per-query interpolation.
///
/// # Errors
///
/// Those of [`reference_limit_lookup`].
pub fn reference_max_discharge_crate(
    document: &BatteryDocument,
    temperature_deg_c: f64,
    soc_percent: f64,
) -> Result<Option<f64>, Error> {
    let c = &document.hard_cutoffs;
    if !(c.discharge_allowed_below_deg_c <= temperature_deg_c
        && temperature_deg_c <= c.discharge_allowed_above_deg_c)
    {
        return Ok(None);
    }
    reference_limit_lookup(
        document,
        &document.discharge_limit_crate,
        temperature_deg_c,
        soc_percent,
    )
}

// --------------------------------------------------------------------------------------
// Compilation
// --------------------------------------------------------------------------------------

/// The largest `npy_intp` as a float: 2^63.
const MAX_INTP: f64 = 9_223_372_036_854_775_807.0;

/// `np.arange(start, stop, step)` of floats (numpy 2.4.6, `PyArray_ArangeObj`).
///
/// The length is `ceil((stop - start) / step)`; a quotient of zero from a nonzero span
/// (underflow, an infinite step) gives one element unless its sign bit is set. The
/// elements are `start + i * delta` with `delta = (start + step) - start`.
///
/// # Errors
///
/// `ValueError` `arange: cannot compute length` (NaN), `Maximum allowed size exceeded`
/// (a length beyond 64 bits) and `array is too big; ...`; `Error::Undefined` above
/// [`MEMORY_BOUND`] bytes.
fn arange(start: f64, stop: f64, step: f64) -> Result<Vec<f64>, Error> {
    let span = stop - start;
    let value = py::true_div(span, step)?;
    let ceiled = value.ceil();
    if ceiled.is_nan() {
        return Err(Error::value("arange: cannot compute length"));
    }
    if !(-MAX_INTP - 1.0..=MAX_INTP).contains(&ceiled) {
        return Err(Error::value("Maximum allowed size exceeded"));
    }
    // (npy_intp)ceiled: 2^63 itself passes the check and wraps to the smallest int.
    #[allow(clippy::cast_possible_truncation)]
    let mut length: i64 = if ceiled >= 9_223_372_036_854_775_808.0 {
        i64::MIN
    } else {
        ceiled as i64
    };
    if value == 0.0 && span != 0.0 {
        length = i64::from(!value.is_sign_negative());
    }
    if length <= 0 {
        return Ok(Vec::new());
    }
    let count =
        usize::try_from(length).map_err(|_| Error::value("Maximum allowed size exceeded"))?;
    let bytes = u64::try_from(length).unwrap_or(u64::MAX).saturating_mul(8);
    if bytes > u64::try_from(i64::MAX).unwrap_or(u64::MAX) {
        return Err(Error::from(CreateError::TooBig));
    }
    if bytes > MEMORY_BOUND {
        return Err(Error::Undefined(format!(
            "np.arange of {length} elements takes {bytes} bytes: whether the reference gets \
             them depends on the memory of its machine, and the port creates no array above \
             {MEMORY_BOUND} bytes"
        )));
    }
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| Error::Undefined(format!("no memory for {count} elements")))?;
    values.push(start);
    if count > 1 {
        let second = start + step;
        let delta = second - start;
        values.push(second);
        for i in 2..count {
            #[allow(clippy::cast_precision_loss)]
            values.push(start + i as f64 * delta);
        }
    }
    Ok(values)
}

/// `precompute_limit_maps`: both limit maps resampled onto dense, uniform grids.
///
/// # Errors
///
/// `ValueError` `t_step and s_step must be positive`, `axis span smaller than step
/// size`, and the errors of `np.arange` and `np.empty` (see [`arange`]).
///
/// The maps of a document that clamps also clamp a SOC outside the axis range; without
/// interpolation a limit exists at the exact breakpoints only, which the maps then hold.
pub fn precompute_limit_maps(
    document: &BatteryDocument,
    t_step: f64,
    s_step: f64,
    apply_cutoffs: bool,
) -> Result<
    (
        PrecomputedChargeDischargeLimitMap,
        PrecomputedChargeDischargeLimitMap,
    ),
    Error,
> {
    if t_step <= 0.0 || s_step <= 0.0 {
        return Err(Error::value("t_step and s_step must be positive"));
    }
    let temps = &document.temperature_deg_c;
    let socs = &document.soc_percent;
    let cutoffs = &document.hard_cutoffs;
    let (Some(&t_first), Some(&t_last)) = (temps.first(), temps.last()) else {
        return Err(Error::index(
            "index 0 is out of bounds for axis 0 with size 0",
        ));
    };
    let (Some(&s_first), Some(&s_last)) = (socs.first(), socs.last()) else {
        return Err(Error::index(
            "index 0 is out of bounds for axis 0 with size 0",
        ));
    };
    let (t_lo, t_hi) = if apply_cutoffs {
        (
            py::min(
                py::min(t_first, cutoffs.charge_allowed_below_deg_c),
                cutoffs.discharge_allowed_below_deg_c,
            ),
            py::max(
                py::max(t_last, cutoffs.charge_allowed_above_deg_c),
                cutoffs.discharge_allowed_above_deg_c,
            ),
        )
    } else {
        (t_first, t_last)
    };
    let t_grid = arange(t_lo, t_hi + t_step * 0.5, t_step)?;
    let s_grid = arange(s_first, s_last + s_step * 0.5, s_step)?;
    let (Some(&t_min), Some(&s_min)) = (t_grid.first(), s_grid.first()) else {
        return Err(Error::value("axis span smaller than step size"));
    };
    let n_temp = i64::try_from(t_grid.len()).unwrap_or(i64::MAX);
    let n_soc = i64::try_from(s_grid.len()).unwrap_or(i64::MAX);
    let resample = |values: &[Vec<f64>],
                    cutoff_lo: Option<f64>,
                    cutoff_hi: Option<f64>|
     -> Result<PrecomputedChargeDischargeLimitMap, Error> {
        let mut grid = NdArray::try_filled(&[t_grid.len(), s_grid.len()], f64::NAN)?;
        let cells = grid.as_mut_slice();
        for (i, &t) in t_grid.iter().enumerate() {
            for (j, &s) in s_grid.iter().enumerate() {
                let value = reference_limit_lookup(document, values, t, s)?;
                cells[i * s_grid.len() + j] = value.unwrap_or(f64::NAN);
            }
        }
        let points = if document.interpolation == Interpolation::None {
            let mut points = Vec::with_capacity(temps.len().saturating_mul(socs.len()));
            for (i, &t) in temps.iter().enumerate() {
                for (j, &s) in socs.iter().enumerate() {
                    points.push(((t, s), grid_item(values, i, j)?));
                }
            }
            Some(points)
        } else {
            None
        };
        Ok(PrecomputedChargeDischargeLimitMap {
            // `out.setflags(write=False)`: compiled profiles are cached and shared.
            grid: LimitGrid::new(grid, true),
            t_min,
            t_step,
            s_min,
            s_step,
            n_temp,
            n_soc,
            fill: None,
            allowed_min_deg_c: cutoff_lo,
            allowed_max_deg_c: cutoff_hi,
            clamp: document.out_of_range_behavior == OutOfRangeBehavior::ClampToNearest,
            points,
        })
    };
    let charge_map = resample(
        &document.charge_limit_crate,
        apply_cutoffs.then_some(cutoffs.charge_allowed_below_deg_c),
        apply_cutoffs.then_some(cutoffs.charge_allowed_above_deg_c),
    )?;
    let discharge_map = resample(
        &document.discharge_limit_crate,
        apply_cutoffs.then_some(cutoffs.discharge_allowed_below_deg_c),
        apply_cutoffs.then_some(cutoffs.discharge_allowed_above_deg_c),
    )?;
    Ok((charge_map, discharge_map))
}

/// `compile_battery_profile`: a document precomputed into a [`BatteryProfile`].
///
/// # Errors
///
/// Those of [`precompute_limit_maps`] (with the cutoffs applied).
pub fn compile_battery_profile(
    document: &BatteryDocument,
    t_step: f64,
    s_step: f64,
) -> Result<BatteryProfile, Error> {
    let (charge_map, discharge_map) = precompute_limit_maps(document, t_step, s_step, true)?;
    Ok(BatteryProfile {
        battery_model: document.battery_model.clone(),
        chemistry: document.chemistry.clone(),
        nominal_voltage_v: document.nominal_voltage_v,
        max_charge_power_w: document.max_charge_power_w,
        max_discharge_power_w: document.max_discharge_power_w,
        technical_min_soc_percent: document.technical_min_soc_percent,
        technical_max_soc_percent: document.technical_max_soc_percent,
        charge_efficiency: PrecomputedEfficiencyCurve::from_curve(&document.charge_efficiency)?,
        discharge_efficiency: PrecomputedEfficiencyCurve::from_curve(
            &document.discharge_efficiency,
        )?,
        limit_unit: document.limit_unit.clone(),
        charge_map,
        discharge_map,
        nominal_capacity_wh: document.nominal_capacity_wh,
        full_charge_interval_days: document.full_charge_interval_days,
        full_charge_detect_percentage: document.full_charge_detect_percentage,
        efficiency_reference_capacity_wh: document.efficiency_reference_capacity_wh.clone(),
        scale_efficiency_curves: document.scale_efficiency_curves,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The classes of `grid[i, 0]` numpy 2.4.6 gives for ints beyond 64 bits, measured:
    /// `2**63` and `2**64 - 2048` raise `OverflowError`, `2**64` and `-2**63 - 2048`
    /// the `IndexError` of an invalid index. No lookup with counts of 64 bits rounds to
    /// the latter (`PORTING.md`), so no golden case holds it.
    #[test]
    fn rounded_indexes_beyond_64_bits() {
        let class = |x: f64| match py_round(x).and_then(RoundedIndex::to_intp) {
            Ok(index) => format!("{index}"),
            Err(error) => {
                use eos_numeric::PyException as _;
                error.class_name().to_owned()
            }
        };
        assert_eq!(class(TWO_POW_63), "OverflowError");
        assert_eq!(class(2.0 * TWO_POW_63 - 2048.0), "OverflowError");
        assert_eq!(class(2.0 * TWO_POW_63), "IndexError");
        assert_eq!(class(-TWO_POW_63 - 2048.0), "IndexError");
        assert_eq!(class(-TWO_POW_63), "-9223372036854775808");
        assert_eq!(class(TWO_POW_63 - 1024.0), "9223372036854774784");
    }
}
