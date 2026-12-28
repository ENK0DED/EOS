//! Hybrid inverter model.
//!
//! Port of `akkudoktoreos/devices/models/inverter.py`.
//!
//! An inverter bridges the DC side (PV, battery) and the AC side (house, grid). Its AC power
//! limit bounds the energy that passes through it in a slot: direct PV consumption, battery
//! discharge and export. Conversion efficiencies are constant or depend on the AC load
//! (a curve of `(load_fraction, efficiency)` points). Grid charging of its battery is
//! limited by `max_ac_charge_power_w`.
//!
//! Parameters are flattened into the same arrays as in Python:
//!
//! - `fields`: `(n_inverters, N_FIELDS)` scalar parameters, columns `F_*`
//! - `curve_x` / `curve_y`: `(n_inverters, 2, n_points)` curve points of the DC to AC curve
//!   (index [`DC_TO_AC`]) and the AC to DC curve (index [`AC_TO_DC`]); `F_*_POINTS` is the
//!   number of valid points
//!
//! Where a division of the Python code can have a divisor of 0, the compiled Python code
//! raises `ZeroDivisionError("division by zero")` and the function here returns that error
//! ([`njit::true_div`]). This only happens with curves that are not valid (a load fraction
//! twice, an efficiency of 0) and with a point count of 0.

use eos_numeric::unchecked::{Leading, Unchecked};
use eos_numeric::{NdArray, njit, py};

use crate::error::{Error, compiled_ints, signed, truth_element};

/// Column of `fields`: maximum AC power \[W\].
pub const F_MAX_POWER_W: usize = 0;
/// Column of `fields`: constant DC to AC efficiency.
pub const F_DC_TO_AC_EFFICIENCY: usize = 1;
/// Column of `fields`: constant AC to DC efficiency.
pub const F_AC_TO_DC_EFFICIENCY: usize = 2;
/// Column of `fields`: limit of the AC power drawn for charging \[W\], NaN for no limit.
pub const F_MAX_AC_CHARGE_W: usize = 3;
/// Column of `fields`: 1 if the grid charge level caps the total charge power, else 0.
pub const F_AC_LIMITS_TOTAL_CHARGE: usize = 4;
/// Column of `fields`: number of points of the DC to AC curve, 0 without curve.
pub const F_DC_TO_AC_POINTS: usize = 5;
/// Column of `fields`: number of points of the AC to DC curve, 0 without curve.
pub const F_AC_TO_DC_POINTS: usize = 6;
/// Column of `fields`: index of the attached battery, -1 without.
pub const F_BATTERY: usize = 7;
/// Column of `fields`: AC demand of the idle inverter without PV generation \[W\].
pub const F_STANDBY_POWER_W: usize = 8;
/// Number of columns of `fields`.
pub const N_FIELDS: usize = 9;

/// Index of the DC to AC curve in `curve_x` and `curve_y`.
pub const DC_TO_AC: usize = 0;
/// Index of the AC to DC curve in `curve_x` and `curve_y`.
pub const AC_TO_DC: usize = 1;

/// Parameters of an inverter and the battery attached to it.
#[derive(Debug, Clone, PartialEq)]
pub struct InverterParams {
    /// Maximum AC power \[W\].
    pub max_power_w: f64,
    /// Index of the attached battery in the problem's battery list, or `None`.
    pub battery_index: Option<usize>,
    /// Constant DC to AC efficiency, used without curve.
    pub dc_to_ac_efficiency: f64,
    /// Constant AC to DC efficiency; 0 disables AC charging.
    pub ac_to_dc_efficiency: f64,
    /// `(load_fraction, efficiency)` points; replaces the constant.
    pub dc_to_ac_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// Same for the AC to DC conversion of grid charging.
    pub ac_to_dc_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// Limit of the AC power drawn for charging, `None` for none.
    pub max_ac_charge_power_w: Option<f64>,
    /// The grid charge level caps the total charge power, PV included (surplus above it is
    /// exported instead of stored).
    pub ac_charge_limits_total_charge: bool,
    /// Load fraction at which the DC to AC curve values stored energy where no single
    /// conversion is known (terminal value, break-even of grid charging).
    pub dc_to_ac_efficiency_reference_load_fraction: f64,
    /// AC input while idle without PV generation \[W\].
    pub standby_power_w: f64,
}

impl InverterParams {
    /// Returns the parameters of an inverter with the defaults of the Python dataclass:
    /// battery 0, efficiencies of 1, no curves, no AC charge limit, reference load 0.06,
    /// no standby power.
    ///
    /// The constructor of `inverter.py:InverterParams`.
    #[must_use]
    pub fn new(max_power_w: f64) -> Self {
        Self {
            max_power_w,
            battery_index: Some(0),
            dc_to_ac_efficiency: 1.0,
            ac_to_dc_efficiency: 1.0,
            dc_to_ac_efficiency_curve: None,
            ac_to_dc_efficiency_curve: None,
            max_ac_charge_power_w: None,
            ac_charge_limits_total_charge: false,
            dc_to_ac_efficiency_reference_load_fraction: 0.06,
            standby_power_w: 0.0,
        }
    }
}

/// The parameters of inverters, flattened into arrays (see the module description).
#[derive(Debug, Clone, PartialEq)]
pub struct PackedInverters {
    /// Scalar parameters, shape `(n_inverters, N_FIELDS)`.
    pub fields: NdArray<f64>,
    /// Load fractions of the curve points, shape `(n_inverters, 2, n_points)`.
    pub curve_x: NdArray<f64>,
    /// Efficiencies of the curve points, shape `(n_inverters, 2, n_points)`.
    pub curve_y: NdArray<f64>,
}

/// Returns the DC to AC efficiency used to value stored energy without a known conversion.
///
/// Constant without curve, else the curve at the configured reference load.
///
/// Port of `inverter.py:reference_dc_to_ac_efficiency`.
///
/// # Errors
///
/// What [`pack_inverters`] returns.
pub fn reference_dc_to_ac_efficiency(
    inverter: &InverterParams,
    slot_duration_h: f64,
) -> Result<f64, Error> {
    let packed = pack_inverters(std::slice::from_ref(inverter))?;
    let max_power_wh = inverter.max_power_w * slot_duration_h;
    // The arrays were packed for this one inverter: it is inverter 0 of them, and the
    // number of points is that of its curve, which the arrays hold.
    dc_to_ac_efficiency_at(
        &packed.fields,
        &packed.curve_x,
        &packed.curve_y,
        0,
        inverter.dc_to_ac_efficiency_reference_load_fraction * max_power_wh,
        slot_duration_h,
        1.0,
    )
}

/// Flattens inverter parameters into `(fields, curve_x, curve_y)`.
///
/// Port of `inverter.py:pack_inverters`.
///
/// # Errors
///
/// `ValueError` for a standby power that is negative or not finite.
pub fn pack_inverters(inverters: &[InverterParams]) -> Result<PackedInverters, Error> {
    let count = inverters.len();
    let mut fields = NdArray::filled(&[count, N_FIELDS], 0.0);
    let mut width = 2;
    for inverter in inverters {
        let curves = [
            &inverter.dc_to_ac_efficiency_curve,
            &inverter.ac_to_dc_efficiency_curve,
        ];
        for curve in curves.into_iter().flatten() {
            width = py::max(width, curve.len());
        }
    }
    let mut curve_x = NdArray::filled(&[count, 2, width], 0.0);
    let mut curve_y = NdArray::filled(&[count, 2, width], 0.0);
    for (index, inverter) in inverters.iter().enumerate() {
        fields[[index, F_MAX_POWER_W]] = inverter.max_power_w;
        fields[[index, F_DC_TO_AC_EFFICIENCY]] = inverter.dc_to_ac_efficiency;
        fields[[index, F_AC_TO_DC_EFFICIENCY]] = inverter.ac_to_dc_efficiency;
        fields[[index, F_MAX_AC_CHARGE_W]] = inverter.max_ac_charge_power_w.unwrap_or(f64::NAN);
        fields[[index, F_AC_LIMITS_TOTAL_CHARGE]] = if inverter.ac_charge_limits_total_charge {
            1.0
        } else {
            0.0
        };
        fields[[index, F_BATTERY]] = match inverter.battery_index {
            None => -1.0,
            Some(battery) => count_as_f64(battery),
        };
        if !inverter.standby_power_w.is_finite() || inverter.standby_power_w < 0.0 {
            return Err(Error::value(
                "standby_power_w must be finite and non-negative",
            ));
        }
        fields[[index, F_STANDBY_POWER_W]] = inverter.standby_power_w;
        for (kind, curve) in [
            (DC_TO_AC, &inverter.dc_to_ac_efficiency_curve),
            (AC_TO_DC, &inverter.ac_to_dc_efficiency_curve),
        ] {
            let Some(curve) = curve else { continue };
            fields[[index, F_DC_TO_AC_POINTS + kind]] = count_as_f64(curve.len());
            for (position, &(fraction, efficiency)) in curve.iter().enumerate() {
                curve_x[[index, kind, position]] = fraction;
                curve_y[[index, kind, position]] = efficiency;
            }
        }
    }
    Ok(PackedInverters {
        fields,
        curve_x,
        curve_y,
    })
}

/// Returns a count or an index as the float Python stores in `fields`.
fn count_as_f64(count: usize) -> f64 {
    // Exact up to 2^53, like the conversion of a Python int.
    #[allow(clippy::cast_precision_loss)]
    let value = count as f64;
    value
}

/// Returns the DC to AC efficiency of a conversion delivering `ac_wh` in a slot.
///
/// Port of `inverter.py:dc_to_ac_efficiency_at`, compiled code.
///
/// # Errors
///
/// See [`Error`]: the inverter outside the arrays, or more points than the curve arrays
/// hold.
pub fn dc_to_ac_efficiency_at(
    fields: &NdArray<f64>,
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    ac_wh: f64,
    slot_duration_h: f64,
    scale: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let curve_x_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_x", curve_x)?;
    let curve_y_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_y", curve_y)?;
    compiled_ints(&[inverter])?;
    if fields_at.get([inverter, F_DC_TO_AC_POINTS])? == 0.0 {
        return Ok(fields_at.get([inverter, F_DC_TO_AC_EFFICIENCY])?);
    }
    let slot_max_power_wh = fields_at.get([inverter, F_MAX_POWER_W])? * slot_duration_h * scale;
    let load_fraction = if slot_max_power_wh > 0.0 {
        ac_wh / slot_max_power_wh
    } else {
        0.0
    };
    // Python: int(fields[...]). A negative count leaves the loop over the points empty;
    // a NaN, an infinity or a count beyond 64 bits is `i64::MIN` in compiled code, and from
    // that count the loop does not end, see `curve_efficiency`.
    let points = py::njit_int(fields_at.get([inverter, F_DC_TO_AC_POINTS])?);
    curve_efficiency(
        curve_x_at,
        curve_y_at,
        inverter,
        DC_TO_AC,
        points,
        load_fraction,
    )
}

/// Returns the grid charge level the inverter can execute.
///
/// The level is a fraction of the battery's rated charge power. It is capped so that the AC
/// input stays within `max_ac_charge_power_w` and is 0 when AC charging is impossible.
///
/// Port of `inverter.py:ac_charge_factor`, compiled code.
///
/// # Errors
///
/// See [`Error`]: the inverter outside `fields`.
pub fn ac_charge_factor(
    fields: &NdArray<f64>,
    max_charge_w: f64,
    inverter: usize,
    factor: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    compiled_ints(&[inverter])?;
    let mut factor = factor;
    if factor <= 0.0
        || fields_at.get([inverter, F_BATTERY])? < 0.0
        || fields_at.get([inverter, F_AC_TO_DC_EFFICIENCY])? <= 0.0
    {
        return Ok(0.0);
    }
    let max_ac = fields_at.get([inverter, F_MAX_AC_CHARGE_W])?;
    if !max_ac.is_nan() && max_charge_w > 0.0 {
        let capped = max_ac * fields_at.get([inverter, F_AC_TO_DC_EFFICIENCY])? / max_charge_w;
        if capped < factor {
            factor = capped;
        }
    }
    Ok(py::max(factor, 0.0))
}

/// Returns the AC energy a DC energy yields through a load dependent DC to AC conversion.
///
/// The delivered AC energy `a` solves `a = dc_wh * efficiency(a / rated_wh)`; the curve is
/// piecewise linear and clamped, so the equation is solved exactly on each piece. The
/// result is the largest consistent value not above `upper_ac_wh`.
///
/// Port of `inverter.py:solve_ac_for_dc_energy`, compiled code.
///
/// `points` is the number of points of the DC to AC curve. The last point is read at
/// `points - 1`, so without points (0, an inverter without curve) at -1: the last place
/// of the curve array that is indexed, which is (0, 0) unless a curve fills the whole
/// width.
///
/// # Errors
///
/// `ZeroDivisionError` if two neighbouring points of the curve have the same load fraction
/// (and there is something to convert). See [`Error`] for the inverter outside the arrays
/// and for more points than the arrays hold.
pub fn solve_ac_for_dc_energy(
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    points: usize,
    dc_wh: f64,
    rated_wh: f64,
    upper_ac_wh: f64,
) -> Result<f64, Error> {
    let curve_x_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_x", curve_x)?;
    let curve_y_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_y", curve_y)?;
    compiled_ints(&[inverter, points])?;
    let points_int = signed(points);
    if dc_wh <= 0.0 || rated_wh <= 0.0 || upper_ac_wh <= 0.0 {
        return Ok(0.0);
    }
    // From here on `rated_wh` is positive or NaN: a division by it cannot raise.
    let tolerance = 1e-9;
    let mut best = -1.0;
    let infinity = f64::INFINITY;
    let first_fraction = curve_x_at.get([inverter, DC_TO_AC, 0])?;
    let first_efficiency = curve_y_at.get([inverter, DC_TO_AC, 0])?;
    let last_fraction = curve_x_at.get((inverter, DC_TO_AC, points_int - 1))?;
    let last_efficiency = curve_y_at.get((inverter, DC_TO_AC, points_int - 1))?;
    // Clamped ends: constant efficiency below the first and above the last point.
    for candidate_index in 0..2 {
        let (ac_wh, low, high) = if candidate_index == 0 {
            (dc_wh * first_efficiency, -infinity, first_fraction)
        } else {
            (dc_wh * last_efficiency, last_fraction, infinity)
        };
        let fraction = ac_wh / rated_wh;
        if low - tolerance <= fraction
            && fraction <= high + tolerance
            && 0.0 < ac_wh
            && ac_wh <= upper_ac_wh * (1.0 + tolerance)
            && ac_wh > best
        {
            best = ac_wh;
        }
    }
    // range(points - 1): empty without points.
    for position in 0..points.saturating_sub(1) {
        let x0 = curve_x_at.get([inverter, DC_TO_AC, position])?;
        let e0 = curve_y_at.get([inverter, DC_TO_AC, position])?;
        let x1 = curve_x_at.get([inverter, DC_TO_AC, position + 1])?;
        let e1 = curve_y_at.get([inverter, DC_TO_AC, position + 1])?;
        let slope = njit::true_div(e1 - e0, x1 - x0)?;
        let denominator = 1.0 - dc_wh * slope / rated_wh;
        if denominator.abs() < 1e-12 {
            continue;
        }
        // The denominator is not 0 here.
        let ac_wh = dc_wh * (e0 - slope * x0) / denominator;
        let fraction = ac_wh / rated_wh;
        if x0 - tolerance <= fraction
            && fraction <= x1 + tolerance
            && 0.0 < ac_wh
            && ac_wh <= upper_ac_wh * (1.0 + tolerance)
            && ac_wh > best
        {
            best = ac_wh;
        }
    }
    if best >= 0.0 {
        return Ok(py::min(best, upper_ac_wh));
    }
    // No piece holds a solution within the bound (only possible numerically at a kink):
    // converge on it from the bound.
    let mut ac_wh = py::min(upper_ac_wh, dc_wh);
    for _ in 0..50 {
        let efficiency = curve_efficiency_at(
            curve_x,
            curve_y,
            inverter,
            DC_TO_AC,
            points,
            ac_wh / rated_wh,
        )?;
        let next_ac_wh = py::min(dc_wh * efficiency, upper_ac_wh);
        if (next_ac_wh - ac_wh).abs() <= tolerance {
            break;
        }
        ac_wh = next_ac_wh;
    }
    Ok(ac_wh)
}

/// What [`interpolate_curve_points`] returns.
#[derive(Debug, Clone, PartialEq)]
pub enum CurveValue {
    /// The efficiency: for curves of three dimensions, as [`pack_inverters`] builds them.
    Float(f64),
    /// One efficiency per element of a point, for a `curve_y` of more than three
    /// dimensions: the array numba returns then, of the shape of the further dimensions.
    /// That shape can be one only compiled code has, see [`NdArray::from_vec_compiled`].
    Array(NdArray<f64>),
}

/// Returns the efficiency of the first `points` points of a curve at a load fraction.
///
/// Port of `inverter.py:interpolate_curve_points`, compiled code.
///
/// The function takes curves of more than three dimensions too, as numba compiles the
/// reference for them (measured for three to six dimensions of each curve):
///
/// - A point `curve_y[inverter, kind, position]` of a `curve_y` of more dimensions is an
///   array. The arithmetic is that of each of its elements, and the result is an array of
///   the shape of the further dimensions.
/// - A point of a `curve_x` of more dimensions is an array too, and the code compares it
///   in an `if`: it needs one element ([`truth_element`]), and the weight of the
///   interpolation is that of this element.
/// - numba compiles the function if every `return` has the same type. A point of the
///   curve and the interpolated value are the same kind of array only if `curve_y` has at
///   least as many dimensions as `curve_x`; with a `curve_x` of three dimensions any
///   `curve_y` of three or more does.
///
/// The other compiled functions of the reference need a number there and call
/// [`curve_efficiency_at`].
///
/// # Errors
///
/// See [`Error`]: the inverter or the kind outside the arrays, or more points than the
/// arrays hold. `TypingError` for a curve of fewer than three dimensions and for a
/// `curve_x` of more than three with a `curve_y` of fewer than `curve_x`. `ValueError` of
/// numpy for a point of `curve_x` that is an array without elements or with several, and
/// of numba ("array is too big; ...") where the interpolated value is an array of more
/// elements than `i64::MAX` by the product of its dimensions in their order, which only an
/// array without elements that compiled code made can ask for. [`Error::Undefined`] for
/// an interpolated value of more than 2^35 bytes, like every array the port makes.
pub fn interpolate_curve_points(
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    kind: usize,
    points: usize,
    load_fraction: f64,
) -> Result<CurveValue, Error> {
    let curve_x_at: Leading<'_, f64, 3> = Leading::of("curve_x", curve_x)?;
    let curve_y_at: Leading<'_, f64, 3> = Leading::of("curve_y", curve_y)?;
    let (x_shape, shape) = (curve_x_at.rest(), curve_y_at.rest());
    if !x_shape.is_empty() && shape.len() < x_shape.len() {
        return Err(Error::Typing(format!(
            "curve_x has {} dimensions and curve_y has {}: a point of the curve and the \
             interpolated value are arrays of different dimensions, and the compiled \
             reference returns one type",
            curve_x.shape().len(),
            curve_y.shape().len()
        )));
    }
    compiled_ints(&[inverter, kind, points])?;
    if x_shape.is_empty() && shape.is_empty() {
        return curve_efficiency_at(curve_x, curve_y, inverter, kind, points, load_fraction)
            .map(CurveValue::Float);
    }
    // A point is a view of its curve: its elements are read where the code calculates
    // with them, compares them or returns them, not where it takes the view. A part that
    // lies inside its array has the elements of its shape.
    let array = |values: Vec<f64>| {
        NdArray::from_vec_compiled(shape, values)
            .map(CurveValue::Array)
            .map_err(|error| Error::Undefined(error.to_string()))
    };
    let mut first_fraction = truth_element(curve_x_at.part([inverter, kind, 0])?)?;
    let mut first_position = 0;
    if load_fraction <= first_fraction {
        return array(curve_y_at.part([inverter, kind, 0])?.to_vec());
    }
    for position in 1..points {
        let fraction = truth_element(curve_x_at.part([inverter, kind, position])?)?;
        if load_fraction <= fraction {
            // The divisor is not 0: first_fraction < load_fraction <= fraction.
            let weight = (load_fraction - first_fraction) / (fraction - first_fraction);
            let first = curve_y_at.part([inverter, kind, first_position])?;
            let efficiency = curve_y_at.part([inverter, kind, position])?;
            // numba makes a new array for the value, and checks its shape as for every
            // array it makes.
            let mut value = NdArray::try_filled_compiled(shape, 0.0)?;
            for (value, (&first, &efficiency)) in value
                .as_mut_slice()
                .iter_mut()
                .zip(first.iter().zip(efficiency))
            {
                *value = first + weight * (efficiency - first);
            }
            return Ok(CurveValue::Array(value));
        }
        first_fraction = fraction;
        first_position = position;
    }
    array(curve_y_at.part([inverter, kind, first_position])?.to_vec())
}

/// Returns [`interpolate_curve_points`] for curves of three dimensions: the efficiency as
/// a number.
///
/// Port of `inverter.py:interpolate_curve_points`, compiled code, as the compiled
/// functions of the reference call it: they calculate with the result as a number, so
/// numba refuses a `curve_y` of more dimensions for them.
///
/// # Errors
///
/// See [`Error`]: the inverter or the kind outside the arrays, or more points than the
/// arrays hold. `TypingError` for a curve array of another number of dimensions than
/// three.
pub fn curve_efficiency_at(
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    kind: usize,
    points: usize,
    load_fraction: f64,
) -> Result<f64, Error> {
    let curve_x_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_x", curve_x)?;
    let curve_y_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_y", curve_y)?;
    compiled_ints(&[inverter, kind, points])?;
    curve_efficiency(
        curve_x_at,
        curve_y_at,
        inverter,
        kind,
        signed(points),
        load_fraction,
    )
}

/// Returns [`curve_efficiency_at`] for a number of points as compiled code holds it: a
/// signed int, which `dc_to_ac_efficiency_at` makes of a float field.
///
/// The loop is `range(1, points)` of compiled code ([`njit::range`]): empty for a count
/// below 2, and without end for `i64::MIN` (the int of a NaN or of an infinite field).
/// Then it takes the points of the curve in their order until the load fraction is not
/// above one, and behind the curve what follows it in the arrays (measured on numba
/// 0.68.1, golden case `models/inverter/dc_to_ac_efficiency_at`).
fn curve_efficiency(
    curve_x_at: Unchecked<'_, f64, 3>,
    curve_y_at: Unchecked<'_, f64, 3>,
    inverter: usize,
    kind: usize,
    points: i64,
    load_fraction: f64,
) -> Result<f64, Error> {
    let mut first_fraction = curve_x_at.get([inverter, kind, 0])?;
    let mut first_efficiency = curve_y_at.get([inverter, kind, 0])?;
    if load_fraction <= first_fraction {
        return Ok(first_efficiency);
    }
    for position in njit::range(1, points) {
        let fraction = curve_x_at.get((inverter, kind, position))?;
        let efficiency = curve_y_at.get((inverter, kind, position))?;
        if load_fraction <= fraction {
            // The divisor is not 0: first_fraction < load_fraction <= fraction.
            return Ok(first_efficiency
                + (load_fraction - first_fraction) / (fraction - first_fraction)
                    * (efficiency - first_efficiency));
        }
        first_fraction = fraction;
        first_efficiency = efficiency;
    }
    Ok(first_efficiency)
}

/// Returns the AC energy an AC to DC conversion draws to deliver `dc_wh`.
///
/// The AC energy `a` solves `a * efficiency(a / rated_wh) = dc_wh`; on each piece of the
/// curve this is a quadratic that is solved exactly. The smallest consistent value is
/// returned.
///
/// Port of `inverter.py:solve_ac_for_charge_dc_energy`, compiled code.
///
/// `points` is the number of points of the AC to DC curve. The last point is read at
/// `points - 1`, so without points (0, an inverter without curve) at -1: the last place
/// of the curve array that is indexed. That efficiency is 0 unless a curve fills the
/// whole width, and the division by it is the error below.
///
/// # Errors
///
/// `ZeroDivisionError` if an efficiency the energy is divided by is 0 or two neighbouring
/// points of the curve have the same load fraction. See [`Error`] for the inverter outside
/// the arrays and for more points than the arrays hold.
pub fn solve_ac_for_charge_dc_energy(
    curve_x: &NdArray<f64>,
    curve_y: &NdArray<f64>,
    inverter: usize,
    points: usize,
    dc_wh: f64,
    rated_wh: f64,
) -> Result<f64, Error> {
    let curve_x_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_x", curve_x)?;
    let curve_y_at: Unchecked<'_, f64, 3> = Unchecked::of("curve_y", curve_y)?;
    compiled_ints(&[inverter, points])?;
    let points_int = signed(points);
    if dc_wh <= 0.0 {
        return Ok(0.0);
    }
    if rated_wh <= 0.0 {
        return Ok(njit::true_div(
            dc_wh,
            curve_y_at.get((inverter, AC_TO_DC, points_int - 1))?,
        )?);
    }
    // From here on `rated_wh` is positive or NaN: a division by it cannot raise.
    let tolerance = 1e-9;
    let mut best = f64::INFINITY;
    let first_fraction = curve_x_at.get([inverter, AC_TO_DC, 0])?;
    let first_efficiency = curve_y_at.get([inverter, AC_TO_DC, 0])?;
    let last_fraction = curve_x_at.get((inverter, AC_TO_DC, points_int - 1))?;
    let last_efficiency = curve_y_at.get((inverter, AC_TO_DC, points_int - 1))?;
    for candidate_index in 0..2 {
        let (ac_wh, low, high) = if candidate_index == 0 {
            (
                njit::true_div(dc_wh, first_efficiency)?,
                f64::NEG_INFINITY,
                first_fraction,
            )
        } else {
            (
                njit::true_div(dc_wh, last_efficiency)?,
                last_fraction,
                f64::INFINITY,
            )
        };
        let fraction = ac_wh / rated_wh;
        if low - tolerance <= fraction
            && fraction <= high + tolerance
            && 0.0 < ac_wh
            && ac_wh < best
        {
            best = ac_wh;
        }
    }
    // range(points - 1): empty without points.
    for position in 0..points.saturating_sub(1) {
        let x0 = curve_x_at.get([inverter, AC_TO_DC, position])?;
        let e0 = curve_y_at.get([inverter, AC_TO_DC, position])?;
        let x1 = curve_x_at.get([inverter, AC_TO_DC, position + 1])?;
        let e1 = curve_y_at.get([inverter, AC_TO_DC, position + 1])?;
        let slope = njit::true_div(e1 - e0, x1 - x0)?;
        let c = e0 - slope * x0;
        let k = slope / rated_wh;
        if k.abs() < 1e-15 {
            if c > 0.0 {
                let ac_wh = dc_wh / c;
                let fraction = ac_wh / rated_wh;
                if x0 - tolerance <= fraction
                    && fraction <= x1 + tolerance
                    && 0.0 < ac_wh
                    && ac_wh < best
                {
                    best = ac_wh;
                }
            }
            continue;
        }
        let discriminant = c * c + 4.0 * k * dc_wh;
        if discriminant < 0.0 {
            continue;
        }
        let root = discriminant.sqrt();
        for sign in 0..2 {
            // `2.0 * k` is not 0: |k| is at least 1e-15 here.
            let ac_wh = if sign == 0 {
                (-c + root) / (2.0 * k)
            } else {
                (-c - root) / (2.0 * k)
            };
            let fraction = ac_wh / rated_wh;
            if x0 - tolerance <= fraction
                && fraction <= x1 + tolerance
                && 0.0 < ac_wh
                && ac_wh < best
            {
                best = ac_wh;
            }
        }
    }
    if best < f64::INFINITY {
        return Ok(best);
    }
    // Only possible numerically at a kink: converge on it.
    let mut ac_wh = njit::true_div(
        dc_wh,
        curve_efficiency_at(curve_x, curve_y, inverter, AC_TO_DC, points, 1.0)?,
    )?;
    for _ in 0..50 {
        let efficiency = curve_efficiency_at(
            curve_x,
            curve_y,
            inverter,
            AC_TO_DC,
            points,
            ac_wh / rated_wh,
        )?;
        let next_ac_wh = njit::true_div(dc_wh, efficiency)?;
        if (next_ac_wh - ac_wh).abs() <= tolerance {
            break;
        }
        ac_wh = next_ac_wh;
    }
    Ok(ac_wh)
}
