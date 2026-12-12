//! Energy storage model: house battery and electric vehicle.
//!
//! Port of `akkudoktoreos/devices/models/storage.py`.
//!
//! A vehicle is a storage with an availability window (it can only charge while plugged in)
//! and without discharging. The physics: constant or power dependent efficiencies, charge
//! and discharge power limits that depend on the state of charge, a minimum and maximum
//! state of charge, and the fallback of a requested charge level to the next lower level
//! when the battery cannot take it.
//!
//! All state lives in the same flat arrays as in Python:
//!
//! - `fields`: `(n_storages, N_FIELDS)` scalar parameters, columns `F_*`
//! - `tables`: `(n_storages, N_TABLES, 101)` curves per power or SoC percent
//! - `rates`: `(n_storages, n_rates)` charge levels, descending, padded with -1
//!
//! Where a division of the compiled Python code can have a divisor of 0 (a `scale` or an
//! efficiency of 0), Python raises `ZeroDivisionError` and the function here returns that
//! error. Arguments a call changed before it failed stay changed, as in Python.

use eos_numeric::pyfmt::float_repr;
use eos_numeric::unchecked::{Unchecked, UncheckedMut};
use eos_numeric::{NdArray, np, py};

use crate::error::{Error, compiled_ints};

/// Resolution of the dense tables: one value per percent, index 0 ... 100.
pub const TABLE_POINTS: usize = 101;

/// Charge levels of a storage that has none configured.
pub const DEFAULT_CHARGE_RATES: [f64; 11] = [0.0, 0.1, 0.2, 0.3, 0.4, 0.5, 0.6, 0.7, 0.8, 0.9, 1.0];

/// Column of `fields`: capacity \[Wh\].
pub const F_CAPACITY_WH: usize = 0;
/// Column of `fields`: constant charging efficiency.
pub const F_CHARGING_EFFICIENCY: usize = 1;
/// Column of `fields`: constant discharging efficiency.
pub const F_DISCHARGING_EFFICIENCY: usize = 2;
/// Column of `fields`: rated charge power \[W\].
pub const F_MAX_CHARGE_W: usize = 3;
/// Column of `fields`: rated discharge power \[W\].
pub const F_MAX_DISCHARGE_W: usize = 4;
/// Column of `fields`: state of charge at the start of the horizon \[%\].
pub const F_INITIAL_SOC_PCT: usize = 5;
/// Column of `fields`: minimum state of charge \[%\].
pub const F_MIN_SOC_PCT: usize = 6;
/// Column of `fields`: maximum state of charge \[%\].
pub const F_MAX_SOC_PCT: usize = 7;
/// Column of `fields`: levelized cost of storage \[EUR/kWh\].
pub const F_LCOS_PER_KWH: usize = 8;
/// Column of `fields`: 1 for a vehicle, else 0.
pub const F_IS_VEHICLE: usize = 9;
/// Column of `fields`: 1 if the charge power depends on the state of charge.
pub const F_HAS_CHARGE_LIMIT: usize = 10;
/// Column of `fields`: 1 if the discharge power depends on the state of charge.
pub const F_HAS_DISCHARGE_LIMIT: usize = 11;
/// Column of `fields`: 1 if the charging efficiency depends on the power.
pub const F_HAS_CHARGE_EFFICIENCY: usize = 12;
/// Column of `fields`: 1 if the discharging efficiency depends on the power.
pub const F_HAS_DISCHARGE_EFFICIENCY: usize = 13;
/// Column of `fields`: table index per Wh of stored energy (100 / capacity).
pub const F_SOC_INDEX_PER_WH: usize = 14;
/// Column of `fields`: table index per Wh charged in a slot (100 / rated charge energy).
pub const F_CHARGE_INDEX_PER_WH: usize = 15;
/// Column of `fields`: table index per Wh discharged in a slot.
pub const F_DISCHARGE_INDEX_PER_WH: usize = 16;
/// Column of `fields`: charge energy of a slot at rated power \[Wh\].
pub const F_RATED_CHARGE_WH: usize = 17;
/// Column of `fields`: discharge energy of a slot at rated power \[Wh\].
pub const F_RATED_DISCHARGE_WH: usize = 18;
/// Column of `fields`: 1 for a battery that shaves peaks.
pub const F_PEAK_SHAVING: usize = 19;
/// Number of columns of `fields`.
pub const N_FIELDS: usize = 20;

/// Slice of `tables`: raw charge energy of one slot per SoC percent, capped at rated power.
pub const T_CHARGE_LIMIT_WH: usize = 0;
/// Slice of `tables`: raw discharge energy of one slot per SoC percent.
pub const T_DISCHARGE_LIMIT_WH: usize = 1;
/// Slice of `tables`: charging efficiency per percent of rated charge power.
pub const T_CHARGE_EFFICIENCY: usize = 2;
/// Slice of `tables`: discharging efficiency per percent of rated discharge power.
pub const T_DISCHARGE_EFFICIENCY: usize = 3;
/// Number of slices of `tables`.
pub const N_TABLES: usize = 4;

/// The last index of a table, as the signed int the compiled code compares with.
const LAST_TABLE_INDEX: i64 = 100;

/// Parameters of a house battery or an electric vehicle.
///
/// Two storages are equal if all fields but `available` and `discharge_floor_pct` are
/// equal, like the Python dataclass (`compare=False` on those two).
///
/// With a NaN the two differ: here a NaN equals nothing, so a storage with a NaN field or
/// a NaN charge rate is not equal to itself or to its clone. Python compares the fields as
/// a tuple, and a tuple takes the same object for equal before it compares values: there
/// such a storage equals itself, and another one that holds the same float object. Rust
/// values have no identity to reproduce that with: do not rely on `==` where a parameter
/// can be NaN.
#[derive(Debug, Clone)]
pub struct StorageParams {
    /// Capacity \[Wh\]; 0 is a battery that stores nothing.
    pub capacity_wh: f64,
    /// State of charge at the start of the horizon \[%\].
    pub initial_soc_pct: f64,
    /// Discharging stops at this state of charge \[%\]. Vehicles use 0.
    pub min_soc_pct: f64,
    /// Charging stops at this state of charge \[%\].
    pub max_soc_pct: f64,
    /// Constant charging efficiency, used without curve.
    pub charging_efficiency: f64,
    /// Constant discharging efficiency, used without curve.
    pub discharging_efficiency: f64,
    /// Rated charge power \[W\].
    pub max_charge_power_w: f64,
    /// Rated discharge power \[W\], 0 for a vehicle.
    pub max_discharge_power_w: f64,
    /// Levelized cost of storage per kWh the battery delivers \[EUR/kWh\].
    pub lcos_per_kwh: f64,
    /// Charge levels as factor of rated power. A level the storage cannot take falls back
    /// to the next lower one.
    pub charge_rates: Vec<f64>,
    /// Battery only: while it is held, it covers the import above the grid import limit,
    /// and its grid charging is cut to what is left of the limit.
    pub peak_shaving: bool,
    /// Finest step of the charge power \[W\], `None` for only the charge levels. It is used
    /// to fill the grid import limit.
    pub charge_power_step_w: Option<f64>,
    /// 101 charge power limits \[W\], index = SoC percent.
    pub charge_power_limit_w_by_soc: Option<Vec<f64>>,
    /// 101 discharge power limits \[W\], index = SoC percent.
    pub discharge_power_limit_w_by_soc: Option<Vec<f64>>,
    /// `(power_fraction, efficiency)` points of the charge efficiency, replacing the
    /// constant. The fractions must not descend (`np.interp` does not check that, and its
    /// result for other curves depends on its search).
    pub charging_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// Same for discharging.
    pub discharging_efficiency_curve: Option<Vec<(f64, f64)>>,
    /// Electric vehicle: no discharging, charges up to full within a slot.
    pub is_vehicle: bool,
    /// Vehicle only: per slot whether it is plugged in (`None`: always).
    pub available: Option<Vec<bool>>,
    /// Battery only: per slot the state of charge planned discharge stops at \[%\], e.g. a
    /// reserve for unplanned consumption. It only raises `min_soc_pct`; slots it does not
    /// cover, and `None`, keep `min_soc_pct`.
    pub discharge_floor_pct: Option<Vec<f64>>,
    /// Battery only: a full charge is being held until its completion is reported. In this
    /// many slots from slot 0 the battery keeps charging and neither discharges nor
    /// exports.
    pub full_charge_hold_slots: i64,
}

impl StorageParams {
    /// Returns the parameters of a storage with the defaults of the Python dataclass: empty,
    /// 0 % to 100 %, efficiencies of 0.88, 5000 W in both directions, the default charge
    /// levels, no curves, a battery.
    ///
    /// The constructor of `storage.py:StorageParams`.
    #[must_use]
    pub fn new(capacity_wh: f64) -> Self {
        Self {
            capacity_wh,
            initial_soc_pct: 0.0,
            min_soc_pct: 0.0,
            max_soc_pct: 100.0,
            charging_efficiency: 0.88,
            discharging_efficiency: 0.88,
            max_charge_power_w: 5000.0,
            max_discharge_power_w: 5000.0,
            lcos_per_kwh: 0.0,
            charge_rates: DEFAULT_CHARGE_RATES.to_vec(),
            peak_shaving: false,
            charge_power_step_w: None,
            charge_power_limit_w_by_soc: None,
            discharge_power_limit_w_by_soc: None,
            charging_efficiency_curve: None,
            discharging_efficiency_curve: None,
            is_vehicle: false,
            available: None,
            discharge_floor_pct: None,
            full_charge_hold_slots: 0,
        }
    }
}

impl PartialEq for StorageParams {
    fn eq(&self, other: &Self) -> bool {
        // All fields but `available` and `discharge_floor_pct`, like the Python dataclass.
        self.capacity_wh == other.capacity_wh
            && self.initial_soc_pct == other.initial_soc_pct
            && self.min_soc_pct == other.min_soc_pct
            && self.max_soc_pct == other.max_soc_pct
            && self.charging_efficiency == other.charging_efficiency
            && self.discharging_efficiency == other.discharging_efficiency
            && self.max_charge_power_w == other.max_charge_power_w
            && self.max_discharge_power_w == other.max_discharge_power_w
            && self.lcos_per_kwh == other.lcos_per_kwh
            && self.charge_rates == other.charge_rates
            && self.peak_shaving == other.peak_shaving
            && self.charge_power_step_w == other.charge_power_step_w
            && self.charge_power_limit_w_by_soc == other.charge_power_limit_w_by_soc
            && self.discharge_power_limit_w_by_soc == other.discharge_power_limit_w_by_soc
            && self.charging_efficiency_curve == other.charging_efficiency_curve
            && self.discharging_efficiency_curve == other.discharging_efficiency_curve
            && self.is_vehicle == other.is_vehicle
            && self.full_charge_hold_slots == other.full_charge_hold_slots
    }
}

/// The parameters of storages, flattened into arrays (see the module description).
#[derive(Debug, Clone, PartialEq)]
pub struct PackedStorages {
    /// Scalar parameters, shape `(n_storages, N_FIELDS)`.
    pub fields: NdArray<f64>,
    /// Dense curves, shape `(n_storages, N_TABLES, 101)`.
    pub tables: NdArray<f64>,
    /// Charge levels, descending, padded with -1, shape `(n_storages, n_rates)`.
    pub rates: NdArray<f64>,
    /// 1.0 where the storage may charge, shape `(n_storages, slots)`.
    pub available: NdArray<f64>,
}

/// The memory of the arrays [`levels_with_steps`] accounts for, above which the outcome of
/// the reference is that of its machine: 2^35 bytes (32 GiB).
///
/// The reference holds all multiples of the step in an array (8 bytes each) and, to find
/// the ones that are a charge level already, their distances to every positive level in
/// two more arrays (8 bytes per multiple and positive level, the difference and its
/// absolute value). The machine the golden cases come from has 26 GB of memory and no
/// swap. Above 32 GiB for these three arrays alone, Python ends there with a `MemoryError`
/// or is killed by the kernel, and which of the two depends on the machine and its
/// settings. Up to the bound the port returns what Python returns when it has the memory.
const STEP_ARRAYS_BYTES: u128 = 1 << 35;

/// Returns whether the sorted set of these charge rates has no order that follows from
/// the values: several rates of which one is NaN.
///
/// The reference builds a set of the Python floats and sorts it. Two NaN are two members
/// of the set if they are two objects and one member if they are the same object, the set
/// yields a NaN at a place that follows from the address of the object, and a sort leaves
/// a NaN where it finds it. A single NaN is the one member of its set.
#[must_use]
pub fn rates_without_order(rates: &[f64]) -> bool {
    rates.len() > 1 && rates.iter().any(|rate| rate.is_nan())
}

/// Returns the distinct values in their order: of equal values (`0.0` and `-0.0`) the
/// first one, as a Python set keeps them. A single NaN is the one member of its set.
///
/// # Errors
///
/// [`Error::Undefined`] for [`rates_without_order`].
fn distinct(values: &[f64]) -> Result<Vec<f64>, Error> {
    if rates_without_order(values) {
        return Err(Error::Undefined(format!(
            "charge_rates has {} rates and one is NaN: the reference sorts a Python set of \
             them, and the members of a set with a NaN (by the identity of the float objects) \
             and their order (by the address of the NaN) do not follow from the values",
            values.len()
        )));
    }
    let mut kept: Vec<f64> = Vec::with_capacity(values.len());
    for &value in values {
        if !kept.contains(&value) {
            kept.push(value);
        }
    }
    Ok(kept)
}

/// Sorts values without NaN in ascending order, equal values in their order (Python's
/// `sorted`). A slice of one value, the only one that can hold a NaN here, stays as it is.
fn sort_ascending(values: &mut [f64]) {
    values.sort_by(|left, right| left.partial_cmp(right).unwrap_or(std::cmp::Ordering::Equal));
}

/// Returns the value of `math.ceil(x)` or `math.floor(x)` of Python, given the rounded
/// float. Python's int has no upper limit, so the int is the rounded float itself.
fn python_whole(rounded: f64) -> Result<f64, Error> {
    if rounded.is_nan() {
        return Err(Error::value("cannot convert float NaN to integer"));
    }
    if rounded.is_infinite() {
        return Err(Error::Overflow(
            "cannot convert float infinity to integer".to_owned(),
        ));
    }
    Ok(rounded)
}

/// The elements of `np.arange(first, last + 1)` of two Python ints, as the floats they are
/// in a product with a float.
///
/// numpy chooses the type of the array by the two ints, and the type decides the values:
/// see [`Multiples::arange`].
#[derive(Debug, Clone, Copy, PartialEq)]
enum Multiples {
    /// An array of 64 bit ints: `first + index`, converted to a float by the product.
    Int64 { first: i64 },
    /// An array of floats: numpy converts `first` and `first + 1` to floats and fills the
    /// rest with `start + index * (next - start)`. Next to 2^63 `next` is `start`, and all
    /// elements are the same.
    Float64 { start: f64, next: f64 },
    /// An array of Python ints, exact: `first + index`, converted to a float by the product.
    Object { first: i128 },
    /// The one Python int of an array of length 1, of more than 125 bits: a float as it is.
    Single(f64),
}

impl Multiples {
    /// Ints from here on are not held in an `i128`; they are whole floats of at least 73
    /// trailing zero bits.
    #[allow(
        clippy::cast_precision_loss,
        reason = "a power of two is a float exactly"
    )]
    const WIDE: f64 = (1_u128 << 125) as f64;
    /// 2^63: `(double)NPY_MAX_INTP`, and the negative of `NPY_MIN_INTP`.
    const INTP_LIMIT: f64 = 9_223_372_036_854_775_808.0;

    /// Returns the elements of `np.arange(first, last + 1)` and their number, for two
    /// whole floats as Python ints.
    ///
    /// numpy 2.4.6, `PyArray_ArangeObj` and `_calc_length` of
    /// `numpy/_core/src/multiarray/ctors.c`:
    ///
    /// - The length is `ceil(float(stop - start))` (the int is rounded to a float). Beyond
    ///   ±2^63 it is the error "Maximum allowed size exceeded". 2^63 itself passes that
    ///   check and becomes the smallest 64 bit int in the conversion, so the array is empty
    ///   like for every length below 1.
    /// - From 2^60 elements on, the 8 bytes of each do not fit the size of an array:
    ///   "array is too big".
    /// - The type is int64 if both ints fit, object (Python ints) if one is below -2^63 or
    ///   at least 2^64, else float64 (an int from 2^63 on is a uint64, and int64 with
    ///   uint64 gives float64).
    ///
    /// # Errors
    ///
    /// The two `ValueError` above.
    fn arange(first: f64, last: f64) -> Result<(Self, u64), Error> {
        let too_large = || Error::value("Maximum allowed size exceeded");
        if first.abs() >= Self::WIDE || last.abs() >= Self::WIDE {
            // Two different whole floats of which one is this large are at least 2^72
            // apart: the length is beyond ±2^63.
            return if first == last {
                Ok((Self::Single(first), 1))
            } else {
                Err(too_large())
            };
        }
        // Whole floats below 2^125: exact.
        #[allow(clippy::cast_possible_truncation)]
        let (first, stop) = (first as i128, last as i128 + 1);
        #[allow(clippy::cast_precision_loss)]
        let length = (stop - first) as f64;
        if !(-Self::INTP_LIMIT..=Self::INTP_LIMIT).contains(&length) {
            return Err(too_large());
        }
        if length <= 0.0 || length == Self::INTP_LIMIT {
            return Ok((Self::Int64 { first: 0 }, 0));
        }
        #[allow(clippy::cast_possible_truncation, clippy::cast_sign_loss)]
        let length = length as u64;
        if length >= 1 << 60 {
            return Err(Error::value(
                "array is too big; `arr.size * arr.dtype.itemsize` is larger than the maximum \
                 possible size.",
            ));
        }
        let unsigned = |value: i128| (-(1_i128 << 63)..1_i128 << 64).contains(&value);
        let multiples = match (i64::try_from(first), i64::try_from(stop)) {
            (Ok(first), Ok(_)) => Self::Int64 { first },
            #[allow(clippy::cast_precision_loss)]
            _ if unsigned(first) && unsigned(stop) => Self::Float64 {
                start: first as f64,
                next: (first + 1) as f64,
            },
            _ => Self::Object { first },
        };
        Ok((multiples, length))
    }

    /// Returns the element `index` as a float.
    #[allow(
        clippy::cast_precision_loss,
        reason = "the conversion of numpy and Python: to the nearest float, ties to even"
    )]
    fn at(self, index: u64) -> f64 {
        match self {
            Self::Int64 { first } => first.wrapping_add_unsigned(index) as f64,
            Self::Float64 { start, next } => match index {
                0 => start,
                1 => next,
                _ => start + index as f64 * (next - start),
            },
            Self::Object { first } => (first + i128::from(index)) as f64,
            Self::Single(value) => value,
        }
    }
}

/// Returns the charge levels and the multiples of `charge_power_step_w`, ascending.
///
/// Port of `storage.py:levels_with_steps`.
///
/// The multiples lie between the smallest and the largest positive charge level; a
/// multiple within 1e-9 of a positive level is that level and is left out.
///
/// The step is a Python float, like every float of [`StorageParams`]. (With a numpy
/// scalar as step the reference behaves differently: a step of `np.float64(0)` divides to
/// infinity with a warning and raises `OverflowError`, where the float 0.0 raises
/// `ZeroDivisionError`. The port takes the float.)
///
/// The result follows the reference for every step:
///
/// - The first and the last multiple are Python ints without an upper limit, and
///   `np.arange` chooses the type of its array by them: 64 bit ints, floats (from 2^63
///   on, where neighbouring multiples become the same float) or Python ints (from 2^64
///   on). A step of 2^-64 W for one level of 1 at 1 W has the one multiple 2^64, the level
///   itself.
/// - An infinite step has the one multiple 0, and 0 times infinity is NaN: the result is
///   the levels and a NaN behind them.
/// - A single charge rate that is NaN is returned as it is: it is not positive, so there
///   are no multiples.
/// - Multiples that are levels already take no memory here. The reference holds all
///   multiples in arrays, so above 2^35 bytes (32 GiB) for them it fails for lack of
///   memory.
///
/// # Errors
///
/// What Python raises: `ZeroDivisionError` ("float division by zero") for a step of 0,
/// `ValueError` for a step or a rated power of NaN, `OverflowError` where a level times
/// the rated power over the step is infinite, and the `ValueError` of `np.arange` for more
/// multiples than an array can have ("Maximum allowed size exceeded" above 2^63, "array is
/// too big; ..." from 2^60 on).
///
/// [`Error::Undefined`] in two cases, where the result of the reference does not follow
/// from its source and its input:
///
/// - Several charge rates of which one is NaN: the order of a Python set with a NaN
///   follows from the addresses of its float objects. An exception that every order of
///   the set raises comes first: the reference divides the first and the last positive
///   level of its list by the step, so a step of 0 is the `ZeroDivisionError` whatever the
///   order, and so is the `ValueError` or the `OverflowError` of the conversion if the
///   quotient of every positive level (or of all but one, with two or more) is NaN, or is
///   infinite. Then it asks `np.arange` for the multiples between the two, and where every
///   pair of positive levels is refused in the same way, that `ValueError` is the result:
///   the rates NaN, 0.5 and 1 at 1 W with a step of 2^-65 W are "Maximum allowed size
///   exceeded" from 0.5 to 1 and from 1 to 0.5. Measured for one to three positive rates
///   beside a NaN.
/// - More multiples than fit 2^35 bytes (32 GiB) of the arrays of the reference: 8 bytes
///   per multiple, and 16 more per multiple and positive level. Below 2^60 multiples numpy
///   tries to allocate them, and on the machine of the golden cases (26 GB, no swap)
///   Python then ends with a `MemoryError` or is killed, which depends on the machine and
///   its settings. Up to the bound the port returns what Python returns when it has the
///   memory.
pub fn levels_with_steps(storage: &StorageParams) -> Result<Vec<f64>, Error> {
    let mut levels = match distinct(&storage.charge_rates) {
        Ok(levels) => levels,
        Err(no_order) => return Err(error_of_every_order(storage).unwrap_or(no_order)),
    };
    sort_ascending(&mut levels);
    let positive: Vec<f64> = levels
        .iter()
        .copied()
        .filter(|&level| level > 0.0)
        .collect();
    let Some(step_w) = storage.charge_power_step_w else {
        return Ok(levels);
    };
    if positive.is_empty() || storage.max_charge_power_w <= 0.0 {
        return Ok(levels);
    }
    let divide = |level: f64| multiple_of(storage, step_w, level);
    let first = python_whole(divide(positive[0])?.ceil())?;
    let last = python_whole(divide(positive[positive.len() - 1])?.floor())?;
    let (multiples, count) = Multiples::arange(first, last)?;
    let needed = 8 * u128::from(count) * (1 + 2 * positive.len() as u128);
    if needed > STEP_ARRAYS_BYTES {
        return Err(Error::Undefined(format!(
            "charge_power_step_w {} W has {count} multiples between the charge levels: the \
             reference holds them and their distances to the {} positive levels in arrays \
             of {needed} bytes, more than the {STEP_ARRAYS_BYTES} bytes up to which its \
             result does not depend on the memory of its machine",
            float_repr(step_w),
            positive.len()
        )));
    }
    // steps = np.arange(first, last + 1) * step_w / max_charge_power_w
    let mut steps = Vec::new();
    for index in 0..count {
        let step = multiples.at(index) * step_w / storage.max_charge_power_w;
        // np.min(np.abs(step - positive), initial=1.0) <= 1e-9
        let mut nearest = 1.0;
        for &level in &positive {
            nearest = np::minimum(nearest, (step - level).abs());
        }
        let listed = nearest <= 1e-9;
        if !listed {
            steps.push(step);
        }
    }
    // Only an infinite step gives a NaN: its one multiple is 0, and 0 * inf is NaN.
    // Python's sort leaves it behind the ascending levels, because no comparison with a
    // NaN is true.
    let ordered = !steps.iter().any(|step| step.is_nan());
    levels.extend(steps);
    if ordered {
        sort_ascending(&mut levels);
    }
    Ok(levels)
}

/// Returns `level * max_charge_power_w / step_w` of `levels_with_steps`, a division of
/// Python floats.
fn multiple_of(storage: &StorageParams, step_w: f64, level: f64) -> Result<f64, Error> {
    py::true_div(level * storage.max_charge_power_w, step_w).map_err(|_| Error::FloatDivisionByZero)
}

/// Returns the exception `levels_with_steps` raises for every order of its set of charge
/// rates, `None` if the outcome depends on the order. For charge rates of
/// [`rates_without_order`].
///
/// The reference takes the positive members of the sorted set in their order, converts
/// `ceil(first * power / step)` and then `floor(last * power / step)` to ints and asks
/// `np.arange` for the ints from the one to the other. With one positive level both are
/// that level. With several, any two different ones can be the first and the last
/// (measured for one to three positive rates beside a NaN). So the function goes through
/// every such pair in that order of the reference, and the exception is that of every
/// order if every pair raises the same one: a conversion every level fails, or all but one
/// (that one is then the first or the last of a pair, and the other one raises), or a
/// range of `np.arange` that is too long whichever level it starts from.
///
/// The pairs are the square of the number of positive rates. The search ends at the first
/// pair that raises nothing or something else, which is the first pair for charge rates
/// whose step fits them.
fn error_of_every_order(storage: &StorageParams) -> Option<Error> {
    let step_w = storage.charge_power_step_w?;
    let mut positive: Vec<f64> = Vec::new();
    for &rate in &storage.charge_rates {
        if rate > 0.0 && !positive.contains(&rate) {
            positive.push(rate);
        }
    }
    // Python: `not positive or max_charge_power_w <= 0.0` returns the levels.
    if positive.is_empty() || storage.max_charge_power_w <= 0.0 {
        return None;
    }
    // What the reference raises with these two levels as the first and the last one.
    let raised = |first: f64, last: f64| -> Option<Error> {
        let first =
            multiple_of(storage, step_w, first).and_then(|quotient| python_whole(quotient.ceil()));
        let last = || {
            multiple_of(storage, step_w, last).and_then(|quotient| python_whole(quotient.floor()))
        };
        first
            .and_then(|first| Multiples::arange(first, last()?))
            .err()
    };
    let single = positive.len() == 1;
    let mut common: Option<Error> = None;
    for (first_index, &first) in positive.iter().enumerate() {
        for (last_index, &last) in positive.iter().enumerate() {
            if first_index == last_index && !single {
                continue;
            }
            let error = raised(first, last)?;
            match &common {
                Some(other) if *other != error => return None,
                Some(_) => {}
                None => common = Some(error),
            }
        }
    }
    common
}

/// Interpolates an efficiency curve at every power percent 0 ... 100.
///
/// Port of `storage.py:_dense_curve`.
///
/// # Errors
///
/// `ValueError` for a curve without points, as the unpacking in Python raises it.
pub fn dense_curve(curve: &[(f64, f64)]) -> Result<Vec<f64>, Error> {
    if curve.is_empty() {
        return Err(Error::value(
            "not enough values to unpack (expected 2, got 0)",
        ));
    }
    let fractions: Vec<f64> = curve.iter().map(|point| point.0).collect();
    let efficiencies: Vec<f64> = curve.iter().map(|point| point.1).collect();
    // One call for all points: np.interp starts the search for a point at the interval of
    // the point before, which shows in a curve whose fractions are not ascending.
    Ok(np::interp_array(
        &np::linspace(0.0, 1.0, TABLE_POINTS),
        &fractions,
        &efficiencies,
    )?)
}

/// Writes the energies of a power limit per SoC percent into a table.
///
/// numpy assigns a list of 101 values or repeats a single value; other lengths fail.
fn write_limit_table(
    tables: &mut NdArray<f64>,
    index: usize,
    table: usize,
    limits_w: &[f64],
    slot_duration_h: f64,
    rated_wh: f64,
) -> Result<(), Error> {
    if limits_w.len() != TABLE_POINTS && limits_w.len() != 1 {
        return Err(Error::Value(format!(
            "could not broadcast input array from shape ({},) into shape ({TABLE_POINTS},)",
            limits_w.len()
        )));
    }
    for point in 0..TABLE_POINTS {
        let limit_w = limits_w[if limits_w.len() == 1 { 0 } else { point }];
        tables[[index, table, point]] = py::min(limit_w * slot_duration_h, rated_wh);
    }
    Ok(())
}

/// Flattens storage parameters into the arrays the step functions use.
///
/// Port of `storage.py:pack_storages`.
///
/// - `storages`: storages in plan order (batteries first, then vehicles).
/// - `slot_duration_h`: slot duration \[h\].
/// - `slots`: number of slots of the horizon.
///
/// # Errors
///
/// `ValueError` for a number of slots numpy has no array for ("Maximum allowed dimension
/// exceeded" above `i64::MAX`, "array is too big; ..." for more bytes than that; the
/// arrays are created before a storage is looked at), for a power limit table that has
/// neither 101 values nor one, and for an efficiency curve without points, as numpy and
/// Python raise them.
///
/// [`Error::Undefined`] for several charge rates of which one is NaN (see
/// [`rates_without_order`]; a single NaN rate is the one level), after the storages behind
/// it were packed: an exception of one of them comes first, as the reference raises it
/// whatever the order of the rates was. [`Error::Undefined`] also for arrays of more than
/// 2^35 bytes, see [`Error::Undefined`].
pub fn pack_storages(
    storages: &[StorageParams],
    slot_duration_h: f64,
    slots: usize,
) -> Result<PackedStorages, Error> {
    let count = storages.len();
    let mut fields = NdArray::try_filled(&[count, N_FIELDS], 0.0)?;
    let mut tables = NdArray::try_filled(&[count, N_TABLES, TABLE_POINTS], 0.0)?;
    let width = storages
        .iter()
        .map(|storage| storage.charge_rates.len())
        .max()
        .unwrap_or(1);
    let mut rates = NdArray::try_filled(&[count, py::max(width, 1)], -1.0)?;
    let mut available = NdArray::try_filled(&[count, slots], 1.0)?;
    let mut without_order = None;
    for (index, storage) in storages.iter().enumerate() {
        fields[[index, F_CAPACITY_WH]] = storage.capacity_wh;
        fields[[index, F_CHARGING_EFFICIENCY]] = storage.charging_efficiency;
        fields[[index, F_DISCHARGING_EFFICIENCY]] = storage.discharging_efficiency;
        fields[[index, F_MAX_CHARGE_W]] = storage.max_charge_power_w;
        fields[[index, F_MAX_DISCHARGE_W]] = storage.max_discharge_power_w;
        fields[[index, F_INITIAL_SOC_PCT]] = storage.initial_soc_pct;
        fields[[index, F_MIN_SOC_PCT]] = storage.min_soc_pct;
        fields[[index, F_MAX_SOC_PCT]] = storage.max_soc_pct;
        fields[[index, F_LCOS_PER_KWH]] = storage.lcos_per_kwh;
        fields[[index, F_IS_VEHICLE]] = if storage.is_vehicle { 1.0 } else { 0.0 };
        fields[[index, F_PEAK_SHAVING]] = if storage.peak_shaving && !storage.is_vehicle {
            1.0
        } else {
            0.0
        };
        let rated_charge_wh = storage.max_charge_power_w * slot_duration_h;
        let rated_discharge_wh = storage.max_discharge_power_w * slot_duration_h;
        fields[[index, F_RATED_CHARGE_WH]] = rated_charge_wh;
        fields[[index, F_RATED_DISCHARGE_WH]] = rated_discharge_wh;
        // A rated power or capacity of 0 maps every energy to the 0 % entry.
        fields[[index, F_SOC_INDEX_PER_WH]] = if storage.capacity_wh > 0.0 {
            100.0 / storage.capacity_wh
        } else {
            0.0
        };
        fields[[index, F_CHARGE_INDEX_PER_WH]] = if rated_charge_wh > 0.0 {
            100.0 / rated_charge_wh
        } else {
            0.0
        };
        fields[[index, F_DISCHARGE_INDEX_PER_WH]] = if rated_discharge_wh > 0.0 {
            100.0 / rated_discharge_wh
        } else {
            0.0
        };
        if let Some(limits_w) = &storage.charge_power_limit_w_by_soc {
            fields[[index, F_HAS_CHARGE_LIMIT]] = 1.0;
            write_limit_table(
                &mut tables,
                index,
                T_CHARGE_LIMIT_WH,
                limits_w,
                slot_duration_h,
                rated_charge_wh,
            )?;
        }
        if let Some(limits_w) = &storage.discharge_power_limit_w_by_soc {
            fields[[index, F_HAS_DISCHARGE_LIMIT]] = 1.0;
            write_limit_table(
                &mut tables,
                index,
                T_DISCHARGE_LIMIT_WH,
                limits_w,
                slot_duration_h,
                rated_discharge_wh,
            )?;
        }
        if let Some(curve) = &storage.charging_efficiency_curve {
            fields[[index, F_HAS_CHARGE_EFFICIENCY]] = 1.0;
            for (point, efficiency) in dense_curve(curve)?.into_iter().enumerate() {
                tables[[index, T_CHARGE_EFFICIENCY, point]] = efficiency;
            }
        }
        if let Some(curve) = &storage.discharging_efficiency_curve {
            fields[[index, F_HAS_DISCHARGE_EFFICIENCY]] = 1.0;
            for (point, efficiency) in dense_curve(curve)?.into_iter().enumerate() {
                tables[[index, T_DISCHARGE_EFFICIENCY, point]] = efficiency;
            }
        }
        // sorted(set(charge_rates), reverse=True)
        match distinct(&storage.charge_rates) {
            Ok(mut levels) => {
                sort_ascending(&mut levels);
                for (position, &level) in levels.iter().rev().enumerate() {
                    rates[[index, position]] = level;
                }
            }
            // The reference goes on with rates in an order of its own.
            Err(no_order) => {
                without_order.get_or_insert(no_order);
            }
        }
        if let Some(window) = &storage.available {
            for slot in 0..slots {
                available[[index, slot]] = 0.0;
            }
            for (slot, &plugged) in window.iter().take(slots).enumerate() {
                available[[index, slot]] = if plugged { 1.0 } else { 0.0 };
            }
        }
    }
    match without_order {
        Some(no_order) => Err(no_order),
        None => Ok(PackedStorages {
            fields,
            tables,
            rates,
            available,
        }),
    }
}

/// Returns the discharge floor of every storage and slot \[Wh\], 0 where none is set.
///
/// Port of `storage.py:pack_discharge_floors`.
///
/// See [`StorageParams::discharge_floor_pct`]; a floor below the minimum state of charge
/// has no effect (the step functions take the higher of both).
///
/// # Errors
///
/// `ValueError` for a number of slots numpy has no array for, and [`Error::Undefined`]
/// for an array of more than 2^35 bytes, as [`pack_storages`].
pub fn pack_discharge_floors(
    storages: &[StorageParams],
    slots: usize,
) -> Result<NdArray<f64>, Error> {
    let mut floors = NdArray::try_filled(&[storages.len(), slots], 0.0)?;
    for (index, storage) in storages.iter().enumerate() {
        let Some(floor_pct) = &storage.discharge_floor_pct else {
            continue;
        };
        if storage.is_vehicle {
            continue;
        }
        for (slot, &value) in floor_pct.iter().take(slots).enumerate() {
            floors[[index, slot]] = value / 100.0 * storage.capacity_wh;
        }
    }
    Ok(floors)
}

/// Returns a table entry with the index clamped to `0 ... 100`.
///
/// Port of `storage.py:table_entry`, compiled code.
///
/// # Errors
///
/// See [`Error`]: the storage or the table outside `tables`.
pub fn table_entry(
    tables: &NdArray<f64>,
    storage: usize,
    table: usize,
    index: i64,
) -> Result<f64, Error> {
    let tables: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage, table])?;
    if index <= 0 {
        return Ok(tables.get([storage, table, 0])?);
    }
    if index > LAST_TABLE_INDEX {
        return Ok(tables.get([storage, table, TABLE_POINTS - 1])?);
    }
    Ok(tables.get((storage, table, index))?)
}

/// Returns the entry of an efficiency table as `discharge` and `charge` read it: an index
/// above 100 is the last entry, any other is read unchecked. A negative index counts from
/// the end, and one below -101 (as a very negative energy and NaN give it) reads another
/// table of `tables`, or leaves the array.
fn efficiency_entry(
    tables: Unchecked<'_, f64, 3>,
    storage: usize,
    table: usize,
    index: i64,
) -> Result<f64, Error> {
    if index <= LAST_TABLE_INDEX {
        Ok(tables.get((storage, table, index))?)
    } else {
        Ok(tables.get([storage, table, TABLE_POINTS - 1])?)
    }
}

/// Returns the raw discharge energy of a slot \[Wh\] at the current state of charge.
///
/// Port of `storage.py:discharge_slot_cap_wh`, compiled code.
///
/// # Errors
///
/// See [`Error`]: the storage outside `fields` or `tables`.
pub fn discharge_slot_cap_wh(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    soc_wh: f64,
    storage: usize,
    slot_duration_h: f64,
    scale: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage])?;
    if fields_at.get([storage, F_HAS_DISCHARGE_LIMIT])? == 0.0 {
        return Ok(fields_at.get([storage, F_MAX_DISCHARGE_W])? * slot_duration_h * scale);
    }
    let index = py::njit_int(soc_wh * fields_at.get([storage, F_SOC_INDEX_PER_WH])? + 0.5);
    Ok(table_entry(tables, storage, T_DISCHARGE_LIMIT_WH, index)? * scale)
}

/// Returns the discharging efficiency at the slot power of `slot_raw_wh`.
///
/// Port of `storage.py:discharging_efficiency_at`, compiled code.
///
/// # Errors
///
/// `ZeroDivisionError` if the storage has an efficiency curve and `scale` is 0. See
/// [`Error`] for the storage outside `fields` or `tables`.
pub fn discharging_efficiency_at(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    storage: usize,
    slot_raw_wh: f64,
    scale: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage])?;
    if fields_at.get([storage, F_HAS_DISCHARGE_EFFICIENCY])? == 0.0 {
        return Ok(fields_at.get([storage, F_DISCHARGING_EFFICIENCY])?);
    }
    let index = py::njit_int(
        py::true_div(slot_raw_wh, scale)? * fields_at.get([storage, F_DISCHARGE_INDEX_PER_WH])?
            + 0.5,
    );
    table_entry(tables, storage, T_DISCHARGE_EFFICIENCY, index)
}

/// Returns the DC energy a full-power discharge delivers in one slot.
///
/// Port of `storage.py:rated_discharge_energy_dc_wh`, compiled code.
///
/// # Errors
///
/// `ZeroDivisionError` if the storage has an efficiency curve and `scale` is 0. See
/// [`Error`] for the storage outside `fields` or `tables`.
pub fn rated_discharge_energy_dc_wh(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    storage: usize,
    scale: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage])?;
    let rated_slot_wh = fields_at.get([storage, F_RATED_DISCHARGE_WH])? * scale;
    Ok(rated_slot_wh * discharging_efficiency_at(fields, tables, storage, rated_slot_wh, scale)?)
}

/// Returns the DC energy still deliverable within the slot \[Wh\].
///
/// Port of `storage.py:remaining_discharge_energy_dc_wh`, compiled code.
///
/// `floor_wh` raises the minimum state of charge for this slot (see [`discharge`]); the
/// Python default is 0.
///
/// # Errors
///
/// `ZeroDivisionError` if the storage has an efficiency curve and `scale` is 0. See
/// [`Error`] for the storage outside `fields` or `tables`.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn remaining_discharge_energy_dc_wh(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    soc_wh: f64,
    discharged_raw_wh: f64,
    storage: usize,
    slot_duration_h: f64,
    scale: f64,
    floor_wh: f64,
) -> Result<f64, Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let _: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage])?;
    let cap_wh = discharge_slot_cap_wh(fields, tables, soc_wh, storage, slot_duration_h, scale)?;
    // max() and min() keep their first argument when a comparison with NaN is false: a NaN
    // limit gives a NaN here, a NaN state of charge 0.
    let power_remaining = py::max(cap_wh - discharged_raw_wh, 0.0);
    let mut min_soc_wh = fields_at.get([storage, F_MIN_SOC_PCT])? / 100.0
        * fields_at.get([storage, F_CAPACITY_WH])?;
    if floor_wh > min_soc_wh {
        min_soc_wh = floor_wh;
    }
    let soc_available = py::max(soc_wh - min_soc_wh, 0.0);
    let raw_remaining = py::min(power_remaining, soc_available);
    Ok(raw_remaining
        * discharging_efficiency_at(
            fields,
            tables,
            storage,
            discharged_raw_wh + raw_remaining,
            scale,
        )?)
}

/// Discharges a storage to deliver `request_dc_wh` (DC side).
///
/// Port of `storage.py:discharge`, compiled code.
///
/// The delivery is limited by the request, by the energy above the minimum SoC (or above
/// `floor_wh` where that is higher), and by the discharge power of the slot: the rated
/// power or the SoC dependent limit, and at most `limit_factor` times the rated power (the
/// plan's discharge ceiling). Power already used in this slot counts. The state of charge
/// and the slot counters are updated.
///
/// - `fields`: scalar parameters per storage.
/// - `tables`: dense curves per storage.
/// - `soc`: state of charge per storage \[Wh\], updated.
/// - `discharged_raw`: energy taken from the storage in this slot per storage \[Wh\],
///   updated.
/// - `discharged_dc`: energy delivered in this slot per storage \[Wh\], updated.
/// - `storage`: index of the storage.
/// - `request_dc_wh`: requested DC energy \[Wh\].
/// - `slot_duration_h`: slot duration \[h\].
/// - `scale`: simulated part of the slot (`first_slot_fraction` in slot 0, else 1).
/// - `limit_factor`: ceiling on the discharge power as factor of the rated power.
/// - `floor_wh`: stored energy planned discharge stops at in this slot \[Wh\], e.g. a
///   reserve; it only raises the minimum SoC. The Python default is 0.
///
/// Returns `(delivered_dc_wh, losses_wh)`.
///
/// # Errors
///
/// `ZeroDivisionError` if an efficiency or (with an efficiency curve) `scale` is 0. Nothing
/// was updated then.
///
/// With an efficiency curve the table index is `int(energy of the slot / scale * 100 /
/// rated energy + 0.5)`, read unchecked: above 100 it is the last entry, but a negative
/// one counts from the end, and one below -101 leaves the table. Two kinds of index do
/// that:
///
/// - A negative energy gives a negative index that is a number: -199 is 98 entries before
///   the start of its table, which is entry 3 of the table before it in `tables` (each has
///   101 entries).
/// - A NaN, an infinity and a quotient beyond 64 bits have no int: the conversion gives
///   `i64::MIN`. Plus the 101 entries of the axis and times 8 bytes, only the 101 is left
///   of it: the first entry of the table after this one.
///
/// Inside `tables` the value there is the efficiency, as in the reference; outside it the
/// result is [`Error::Undefined`]. The same holds for a storage outside the arrays.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn discharge(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    soc: &mut [f64],
    discharged_raw: &mut [f64],
    discharged_dc: &mut [f64],
    storage: usize,
    request_dc_wh: f64,
    slot_duration_h: f64,
    scale: f64,
    limit_factor: f64,
    floor_wh: f64,
) -> Result<(f64, f64), Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let tables_at: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    compiled_ints(&[storage])?;
    let mut soc = UncheckedMut::slice("soc", soc);
    let mut discharged_raw = UncheckedMut::slice("discharged_raw", discharged_raw);
    let mut discharged_dc = UncheckedMut::slice("discharged_dc", discharged_dc);
    let mut min_soc_wh = fields_at.get([storage, F_MIN_SOC_PCT])? / 100.0
        * fields_at.get([storage, F_CAPACITY_WH])?;
    if floor_wh > min_soc_wh {
        min_soc_wh = floor_wh;
    }
    let raw_available_wh = py::max(soc.get(storage)? - min_soc_wh, 0.0);
    if raw_available_wh == 0.0 {
        // A measured SoC below the reserve must not be raised by discharging.
        return Ok((0.0, 0.0));
    }
    let already_wh = discharged_raw.get(storage)?;
    let mut efficiency = fields_at.get([storage, F_DISCHARGING_EFFICIENCY])?;
    let mut slot_cap_wh = discharge_slot_cap_wh(
        fields,
        tables,
        soc.get(storage)?,
        storage,
        slot_duration_h,
        scale,
    )?;
    let ceiling_wh = limit_factor * fields_at.get([storage, F_RATED_DISCHARGE_WH])? * scale;
    if ceiling_wh < slot_cap_wh {
        slot_cap_wh = ceiling_wh;
    }
    let mut raw_withdrawal_wh = slot_cap_wh - already_wh;
    if raw_withdrawal_wh < 0.0 {
        raw_withdrawal_wh = 0.0;
    }
    if raw_available_wh < raw_withdrawal_wh {
        raw_withdrawal_wh = raw_available_wh;
    }
    if fields_at.get([storage, F_HAS_DISCHARGE_EFFICIENCY])? != 0.0 {
        // Efficiency at the slot power: what was discharged already plus this request
        // (estimated with the constant efficiency), within the possible withdrawal.
        let mut raw_estimate_wh = py::true_div(request_dc_wh, efficiency)?;
        if raw_estimate_wh > raw_withdrawal_wh {
            raw_estimate_wh = raw_withdrawal_wh;
        }
        let index = py::njit_int(
            py::true_div(already_wh + raw_estimate_wh, scale)?
                * fields_at.get([storage, F_DISCHARGE_INDEX_PER_WH])?
                + 0.5,
        );
        efficiency = efficiency_entry(tables_at, storage, T_DISCHARGE_EFFICIENCY, index)?;
    }
    let max_deliverable_wh = raw_withdrawal_wh * efficiency;
    let delivered_wh = py::min(request_dc_wh, max_deliverable_wh);
    let raw_used_wh = py::true_div(delivered_wh, efficiency)?;
    let new_soc = soc.get(storage)? - raw_used_wh;
    soc.set(storage, py::max(new_soc, min_soc_wh))?;
    discharged_raw.set(storage, already_wh + raw_used_wh)?;
    discharged_dc.set(storage, discharged_dc.get(storage)? + delivered_wh)?;
    Ok((delivered_wh, raw_used_wh - delivered_wh))
}

/// Charges a storage, either with a raw energy or at a charge level.
///
/// Port of `storage.py:charge`, compiled code.
///
/// `by_factor == false`: `request_wh` is the raw energy offered (PV surplus); the storage
/// takes what fits. `by_factor == true`: the request is `factor` of the rated charge power.
/// A battery that cannot take it falls back to the next lower charge level of its list
/// and, if none fits, takes nothing; a vehicle takes the energy up to full.
///
/// The caps of the slot are the rated power (or the SoC dependent limit), the slot cap
/// `charge_cap_raw` and what was charged in this slot already. `soc`, `charged_raw` and
/// `charged_stored` are updated.
///
/// Returns `(stored_wh, losses_wh)`: stored energy and the losses of the efficiency.
///
/// # Errors
///
/// `ZeroDivisionError` if the efficiency or (with an efficiency curve) `scale` is 0.
/// Nothing was updated then.
///
/// With an efficiency curve the table index is read unchecked, as in [`discharge`]. A
/// negative index that is a number counts from the end and, below -101, reads a table
/// before: -199 is entry 3 of the discharge limits, the table before the charging
/// efficiencies (measured: 104 of `arange(404).reshape(1, 4, 101)[0, 2, -199]`), and a
/// more negative one goes back further. The index of a NaN energy (a NaN PV
/// surplus) and of an overflow (`100 / rated energy` of a tiny rated power is infinite)
/// has no int and is `i64::MIN`, which is the first entry of the table after the charging
/// efficiencies: the discharging efficiency at no power. Inside `tables` the value there
/// is the efficiency, as in the reference; outside it the result is [`Error::Undefined`].
/// The same holds for a storage outside the arrays.
#[expect(
    clippy::too_many_arguments,
    reason = "the parameters of the Python function"
)]
pub fn charge(
    fields: &NdArray<f64>,
    tables: &NdArray<f64>,
    rates: &NdArray<f64>,
    soc: &mut [f64],
    charged_raw: &mut [f64],
    charged_stored: &mut [f64],
    charge_cap_raw: &[f64],
    storage: usize,
    request_wh: f64,
    factor: f64,
    by_factor: bool,
    slot_duration_h: f64,
    scale: f64,
) -> Result<(f64, f64), Error> {
    let fields_at: Unchecked<'_, f64, 2> = Unchecked::of("fields", fields)?;
    let tables_at: Unchecked<'_, f64, 3> = Unchecked::of("tables", tables)?;
    let rates: Unchecked<'_, f64, 2> = Unchecked::of("rates", rates)?;
    compiled_ints(&[storage])?;
    let mut soc = UncheckedMut::slice("soc", soc);
    let mut charged_raw = UncheckedMut::slice("charged_raw", charged_raw);
    let mut charged_stored = UncheckedMut::slice("charged_stored", charged_stored);
    let charge_cap_raw = Unchecked::slice("charge_cap_raw", charge_cap_raw);
    let soc_wh = soc.get(storage)?;
    let already_wh = charged_raw.get(storage)?;
    let max_per_slot_wh = py::max(
        py::min(
            fields_at.get([storage, F_MAX_CHARGE_W])? * slot_duration_h * scale,
            charge_cap_raw.get(storage)?,
        ) - already_wh,
        0.0,
    );
    let mut efficiency = fields_at.get([storage, F_CHARGING_EFFICIENCY])?;
    let has_soc_limit = fields_at.get([storage, F_HAS_CHARGE_LIMIT])? != 0.0;
    let mut soc_limit_raw_wh = 0.0;
    if has_soc_limit {
        let index = py::njit_int(soc_wh * fields_at.get([storage, F_SOC_INDEX_PER_WH])? + 0.5);
        soc_limit_raw_wh =
            table_entry(tables, storage, T_CHARGE_LIMIT_WH, index)? * scale - already_wh;
        if soc_limit_raw_wh < 0.0 {
            soc_limit_raw_wh = 0.0;
        }
    }
    if fields_at.get([storage, F_HAS_CHARGE_EFFICIENCY])? != 0.0 {
        // Efficiency at the slot power: what was charged already plus the intended request.
        let mut intended_wh = if by_factor {
            max_per_slot_wh * factor
        } else {
            request_wh
        };
        if intended_wh > max_per_slot_wh {
            intended_wh = max_per_slot_wh;
        }
        if has_soc_limit && soc_limit_raw_wh < intended_wh {
            intended_wh = soc_limit_raw_wh;
        }
        if intended_wh < 0.0 {
            intended_wh = 0.0;
        }
        let index = py::njit_int(
            py::true_div(already_wh + intended_wh, scale)?
                * fields_at.get([storage, F_CHARGE_INDEX_PER_WH])?
                + 0.5,
        );
        efficiency = efficiency_entry(tables_at, storage, T_CHARGE_EFFICIENCY, index)?;
    }

    let max_soc_wh = fields_at.get([storage, F_MAX_SOC_PCT])? / 100.0
        * fields_at.get([storage, F_CAPACITY_WH])?;
    let raw_charge_wh = py::true_div(py::max(max_soc_wh - soc_wh, 0.0), efficiency)?;
    let mut raw_request_wh;
    if by_factor {
        raw_request_wh = max_per_slot_wh * factor;
        if fields_at.get([storage, F_IS_VEHICLE])? != 0.0 {
            // The vehicle ends charging when full, even within a slot.
            if raw_charge_wh <= 0.0 {
                return Ok((0.0, 0.0));
            }
        } else if raw_request_wh > raw_charge_wh {
            // Fall back to the levels below the requested one, highest first.
            let requested = factor;
            for position in 0..rates.shape()[1] {
                let level = rates.get([storage, position])?;
                if level < 0.0 {
                    break;
                }
                if level >= requested {
                    continue;
                }
                raw_request_wh = max_per_slot_wh * level;
                if raw_request_wh <= raw_charge_wh {
                    break;
                }
            }
            if raw_request_wh > raw_charge_wh {
                return Ok((0.0, 0.0));
            }
        }
    } else {
        raw_request_wh = request_wh;
    }

    let mut max_raw_wh = py::min(raw_charge_wh, max_per_slot_wh);
    if has_soc_limit && soc_limit_raw_wh < max_raw_wh {
        max_raw_wh = soc_limit_raw_wh;
    }
    let raw_input_wh = if raw_request_wh < max_raw_wh {
        raw_request_wh
    } else {
        max_raw_wh
    };
    let stored_wh = raw_input_wh * efficiency;
    soc.set(storage, soc_wh + stored_wh)?;
    charged_raw.set(storage, already_wh + raw_input_wh)?;
    charged_stored.set(storage, charged_stored.get(storage)? + stored_wh)?;
    Ok((stored_wh, raw_input_wh - stored_wh))
}
