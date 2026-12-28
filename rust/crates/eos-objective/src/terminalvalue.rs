//! Terminal value of the energy left in the house batteries at the end of the horizon.
//!
//! Port of `akkudoktoreos/optimization/terminalvalue.py`.
//!
//! The plan stops at the horizon, but the energy still stored keeps its worth: it replaces
//! grid imports that would otherwise be paid for afterwards. The first kWh replaces the
//! most expensive hour after the horizon, the next one the second most expensive, and once
//! every hour that PV cannot cover is served, further energy is worth an export at best.
//! [`build_continuation_curve`] builds that concave curve from the trailing window of the
//! horizon; [`crate::tailvalue`] refines it with a lookahead.
//!
//! Several house batteries are valued as one combined battery ([`combine_batteries`]).

use std::collections::BTreeMap;

use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_numeric::unchecked::Unchecked;
use eos_numeric::{njit, np, py};

use crate::Error;
use crate::tailvalue::TailTrace;

/// Value of usable AC battery energy at the end of the horizon, piecewise linear.
///
/// Port of the frozen dataclass `terminalvalue.py:ValueCurve`. [`ValueCurve::default`] is
/// `ValueCurve()`: no breakpoints, clamped at zero.
#[derive(Debug, Clone, PartialEq)]
pub struct ValueCurve {
    /// Breakpoints of usable AC energy \[Wh\], ascending.
    pub energy_wh: Vec<f64>,
    /// Credit at each breakpoint \[EUR\].
    pub value_eur: Vec<f64>,
    /// Tail operating cash flow at each breakpoint (lookahead curve only).
    pub operating_eur: Vec<f64>,
    /// Continuation credit at each breakpoint (lookahead curve only).
    pub continuation_eur: Vec<f64>,
    /// Credit 0 for energy `<= 0` (the concave curve); the lookahead curve interpolates
    /// with end values instead, because an empty battery has a value.
    pub clamp_at_zero: bool,
    /// Energy up to which the curve is backed by residual load.
    pub residual_energy_wh: f64,
    /// What the lookahead recursion left behind to walk the tail path forwards. Not part of
    /// the comparison in the reference (`compare=False`); here it is.
    pub trace: Option<TailTrace>,
}

impl Default for ValueCurve {
    fn default() -> Self {
        Self {
            energy_wh: Vec::new(),
            value_eur: Vec::new(),
            operating_eur: Vec::new(),
            continuation_eur: Vec::new(),
            clamp_at_zero: true,
            residual_energy_wh: 0.0,
            trace: None,
        }
    }
}

impl ValueCurve {
    /// Whether the curve has no breakpoints. `ValueCurve.empty`.
    #[must_use]
    pub fn empty(&self) -> bool {
        self.energy_wh.is_empty()
    }

    /// Returns the credit for `energy_wh` of usable AC energy \[EUR\].
    ///
    /// Port of `terminalvalue.py:ValueCurve.value`.
    ///
    /// # Errors
    ///
    /// What [`interpolate`] returns.
    pub fn value(&self, energy_wh: f64) -> Result<f64, Error> {
        if self.empty() {
            return Ok(0.0);
        }
        interpolate(
            &self.energy_wh,
            &self.value_eur,
            energy_wh,
            self.clamp_at_zero,
        )
    }
}

/// Interpolates linearly like `numpy.interp`; `clamp_at_zero` gives 0 for `x <= 0`.
///
/// Port of `terminalvalue.py:interpolate`, compiled code in the reference. It is not
/// `np.interp`: a binary search for the last point not above `x`, the value of that point
/// if it equals `x`, else the line to the next point.
///
/// # Errors
///
/// `ZeroDivisionError("division by zero")` where the line runs between two neighbouring
/// points of the same energy: around `x` for unsorted points, and for sorted ones too
/// where no comparison holds (`xp = [1, 1]`, `x = NaN`). `fp` is read at the positions of
/// `xp` without a check: a shorter `fp` reads what [`eos_numeric::unchecked`] describes.
pub fn interpolate(xp: &[f64], fp: &[f64], x: f64, clamp_at_zero: bool) -> Result<f64, Error> {
    interpolate_with(xp, Unchecked::slice("fp", fp), x, clamp_at_zero)
}

/// [`interpolate`] with `fp` as compiled code reads it: a view of a part of an array (a row
/// of a table), read at the positions of `xp` without a check.
pub(crate) fn interpolate_with(
    xp: &[f64],
    fp: Unchecked<'_, f64, 1>,
    x: f64,
    clamp_at_zero: bool,
) -> Result<f64, Error> {
    let count = xp.len();
    if count == 0 || (clamp_at_zero && x <= 0.0) {
        return Ok(0.0);
    }
    if x <= xp[0] {
        return Ok(fp.get(0_usize)?);
    }
    if x >= xp[count - 1] {
        return Ok(fp.get(count - 1)?);
    }
    let mut low = 0;
    let mut high = count - 1;
    while high - low > 1 {
        let middle = usize::midpoint(low, high);
        if xp[middle] <= x {
            low = middle;
        } else {
            high = middle;
        }
    }
    if xp[low] == x {
        return Ok(fp.get(low)?);
    }
    // `xp[low + 1]` lies behind a single point, which a NaN `x` reaches (no comparison
    // holds): compiled code reads it unchecked.
    let next = Unchecked::slice("xp", xp).get(low + 1);
    let slope = njit::true_div(fp.get(low + 1)? - fp.get(low)?, next? - xp[low])?;
    Ok(slope * (x - xp[low]) + fp.get(low)?)
}

/// Returns the `window_slots` values in front of `end_slot` (less if the data is short).
///
/// Port of `terminalvalue.py:trailing_window`. `None` for `values` gives no values. The
/// reference returns a view of `values`; this is a copy.
#[must_use]
pub fn trailing_window(values: Option<&[f64]>, end_slot: i64, window_slots: i64) -> Vec<f64> {
    let Some(values) = values else {
        return Vec::new();
    };
    let length = i128::try_from(values.len()).expect("a length");
    let end = py::min(i128::from(end_slot), length);
    let start = py::max(end - i128::from(window_slots), 0);
    if end <= start {
        return Vec::new();
    }
    let start = usize::try_from(start).expect("not negative");
    let end = usize::try_from(end).expect("not negative, at most the length");
    values[start..end].to_vec()
}

/// Returns `np.median` of positive values without NaN: the middle value, or the mean
/// (`np.mean`) of the two middle values of the sorted values.
fn median_of_positive(values: &[f64]) -> f64 {
    let mut sorted = values.to_vec();
    sorted.sort_by(f64::total_cmp);
    let count = sorted.len();
    if count % 2 == 1 {
        np::mean(&sorted[count / 2..=count / 2])
    } else {
        np::mean(&sorted[count / 2 - 1..=count / 2])
    }
}

/// The arguments of [`build_continuation_curve`] (keyword arguments in the reference).
#[derive(Debug, Clone, Copy)]
pub struct ContinuationArgs<'a> {
    /// Import prices of the window \[EUR/Wh\].
    pub prices_per_wh: &'a [f64],
    /// Load per slot of the window \[Wh\].
    pub load_wh: &'a [f64],
    /// PV generation per slot of the window \[Wh\].
    pub pv_wh: &'a [f64],
    /// Feed-in tariff of the window \[EUR/Wh\].
    pub feed_in_per_wh: &'a [f64],
    /// Usable AC energy of a full battery \[Wh\]; the curve ends here.
    pub max_energy_wh: f64,
    /// Levelized cost of storage \[EUR/kWh\] (Python default 0.0).
    pub lcos_per_kwh: f64,
    /// Converts the storage cost from DC to AC energy (Python default 1.0).
    pub dc_to_ac_efficiency: f64,
    /// Whether the battery may feed the grid (Python default `False`).
    pub grid_export_allowed: bool,
    /// Upper bound on the export bandwidth of a positive-tariff slot \[Wh\]; `None` leaves
    /// it uncapped (the Python default).
    pub max_export_wh_per_slot: Option<f64>,
}

impl<'a> ContinuationArgs<'a> {
    /// Returns the arguments with the defaults of the reference for the optional ones.
    #[must_use]
    pub fn new(
        prices_per_wh: &'a [f64],
        load_wh: &'a [f64],
        pv_wh: &'a [f64],
        feed_in_per_wh: &'a [f64],
        max_energy_wh: f64,
    ) -> Self {
        Self {
            prices_per_wh,
            load_wh,
            pv_wh,
            feed_in_per_wh,
            max_energy_wh,
            lcos_per_kwh: 0.0,
            dc_to_ac_efficiency: 1.0,
            grid_export_allowed: false,
            max_export_wh_per_slot: None,
        }
    }
}

/// Builds the concave terminal value curve from the trailing window.
///
/// Port of `terminalvalue.py:build_continuation_curve`.
///
/// Every slot of the window contributes its residual load (load that PV does not cover) at
/// its import price. Sorted by price (stable, so equal prices keep their order) and
/// accumulated, this gives the marginal value of the first, second, ... kWh in the battery.
/// Energy beyond the residual load can only be exported, with direct marketing; it is
/// valued at the median positive tariff. The curve is empty when the window carries no
/// usable information.
#[must_use]
pub fn build_continuation_curve(args: &ContinuationArgs<'_>) -> ValueCurve {
    let window = py::min(
        py::min(args.prices_per_wh.len(), args.load_wh.len()),
        args.pv_wh.len(),
    );
    if window == 0 || args.max_energy_wh <= 0.0 {
        return ValueCurve::default();
    }
    let residual: Vec<f64> = (0..window)
        .map(|slot| np::maximum(args.load_wh[slot] - args.pv_wh[slot], 0.0))
        .collect();
    let prices = &args.prices_per_wh[..window];
    // The divisor is at least 1e-9 or NaN.
    let lcos_per_wh_ac = (args.lcos_per_kwh / 1000.0) / py::max(args.dc_to_ac_efficiency, 1e-9);
    let negated: Vec<f64> = prices.iter().map(|&price| -price).collect();
    let order = np::argsort_stable(&negated);
    let mut energy_points = vec![0.0];
    let mut value_points = vec![0.0];
    let mut cumulative_energy = 0.0;
    let mut cumulative_value = 0.0;
    for index in order {
        let mut slot_energy = residual[index];
        if slot_energy <= 0.0 {
            continue;
        }
        let marginal = py::max(prices[index] - lcos_per_wh_ac, 0.0);
        if marginal <= 0.0 {
            continue;
        }
        slot_energy = py::min(slot_energy, args.max_energy_wh - cumulative_energy);
        if slot_energy <= 0.0 {
            break;
        }
        cumulative_energy += slot_energy;
        cumulative_value += slot_energy * marginal;
        energy_points.push(cumulative_energy);
        value_points.push(cumulative_value);
    }
    let residual_energy_wh = cumulative_energy;
    if args.grid_export_allowed && cumulative_energy < args.max_energy_wh {
        let positive: Vec<f64> = args.feed_in_per_wh[..py::min(window, args.feed_in_per_wh.len())]
            .iter()
            .copied()
            .filter(|&value| value > 0.0)
            .collect();
        let median = if positive.is_empty() {
            0.0
        } else {
            median_of_positive(&positive)
        };
        let export_marginal = py::max(median - lcos_per_wh_ac, 0.0);
        let mut remaining = args.max_energy_wh - cumulative_energy;
        if let Some(bandwidth) = args.max_export_wh_per_slot {
            #[allow(clippy::cast_precision_loss, reason = "float(len), exact below 2^53")]
            let slots = positive.len() as f64;
            remaining = py::min(remaining, bandwidth * slots);
        }
        if export_marginal > 0.0 && remaining > 0.0 {
            cumulative_energy += remaining;
            cumulative_value += remaining * export_marginal;
            energy_points.push(cumulative_energy);
            value_points.push(cumulative_value);
        }
    }
    if energy_points.len() <= 1 {
        return ValueCurve::default();
    }
    ValueCurve {
        energy_wh: energy_points,
        value_eur: value_points,
        residual_energy_wh,
        ..ValueCurve::default()
    }
}

/// Whether two values of the reference compare equal: `==` of Python, which compares the
/// items of tuples by identity first.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Equal {
    Yes,
    No,
    /// The result depends on whether two NaN items are the same float object, which the
    /// values of the port do not record.
    Unknown,
}

impl Equal {
    /// Combines the results of the items of a tuple, or of `all()`: an item that is not
    /// equal decides, whatever the items before were.
    fn and(self, other: Self) -> Self {
        match (self, other) {
            (Self::No, _) | (_, Self::No) => Self::No,
            (Self::Unknown, _) | (_, Self::Unknown) => Self::Unknown,
            (Self::Yes, Self::Yes) => Self::Yes,
        }
    }
}

/// Compares two tuples of floats.
fn floats_equal(left: &[f64], right: &[f64]) -> Equal {
    if left.len() != right.len() {
        return Equal::No;
    }
    left.iter().zip(right).fold(Equal::Yes, |equal, (&a, &b)| {
        equal.and(if a.is_nan() && b.is_nan() {
            Equal::Unknown
        } else if a == b {
            Equal::Yes
        } else {
            Equal::No
        })
    })
}

/// Compares two optional curves: tuples of `(x, y)` tuples, or `None`.
fn curves_equal(left: Option<&[(f64, f64)]>, right: Option<&[(f64, f64)]>) -> Equal {
    match (left, right) {
        (None, None) => Equal::Yes,
        (Some(left), Some(right)) => {
            if left.len() != right.len() {
                return Equal::No;
            }
            left.iter().zip(right).fold(Equal::Yes, |equal, (a, b)| {
                equal.and(floats_equal(&[a.0, a.1], &[b.0, b.1]))
            })
        }
        _ => Equal::No,
    }
}

/// Returns `all(attribute(item) == attribute(items[0]) for item in items)`. The first item
/// compares equal to itself: its items are the same objects. [`Equal::Unknown`] where the
/// result depends on the identity of NaN items; see [`decided`].
fn all_same<T>(items: &[T], compare: impl Fn(&T, &T) -> Equal) -> Equal {
    let Some((first, rest)) = items.split_first() else {
        return Equal::Yes;
    };
    rest.iter()
        .fold(Equal::Yes, |equal, item| equal.and(compare(item, first)))
}

/// Returns the truth of a comparison of [`all_same`], `Undefined` if it depends on the
/// identity of NaN items.
fn decided(equal: Equal) -> Result<bool, Error> {
    match equal {
        Equal::Yes => Ok(true),
        Equal::No => Ok(false),
        Equal::Unknown => Err(Error::undefined(
            "combine_batteries compares tuples that hold NaN: the result depends on whether \
             the NaN items are the same float objects",
        )),
    }
}

/// Returns the sums of the columns of the limit tables (`zip` stops at the shortest),
/// `None` if a table is `None`.
fn summed_table(tables: &[Option<&Vec<f64>>]) -> Option<Vec<f64>> {
    let tables: Vec<&Vec<f64>> = tables.iter().copied().collect::<Option<_>>()?;
    let width = tables.iter().map(|table| table.len()).min().unwrap_or(0);
    Some(
        (0..width)
            .map(|column| {
                let values: Vec<f64> = tables.iter().map(|table| table[column]).collect();
                py::sum(&values)
            })
            .collect(),
    )
}

/// Returns the share of each value in their sum, `1 / n` each if the sum is not positive:
/// `[v / total if total > 0 else 1.0 / n for v in values]`.
fn weights_of(values: &[f64], total: f64) -> Vec<f64> {
    #[allow(clippy::cast_precision_loss, reason = "float(len), exact below 2^53")]
    let count = values.len() as f64;
    values
        .iter()
        .map(|&value| {
            if total > 0.0 {
                value / total
            } else {
                1.0 / count
            }
        })
        .collect()
}

/// Returns `sum(w * v for w, v in zip(weights, values))`.
fn weighted(weights: &[f64], values: impl Iterator<Item = f64>) -> f64 {
    let products: Vec<f64> = weights.iter().zip(values).map(|(w, v)| w * v).collect();
    py::sum(&products)
}

/// Returns `sum(b.<pct> / 100 * b.capacity_wh for b in batteries) / capacity * 100` if
/// the capacity is positive, else `otherwise`.
fn energy_share_pct(
    batteries: &[StorageParams],
    capacity: f64,
    pct: impl Fn(&StorageParams) -> f64,
    otherwise: f64,
) -> f64 {
    if capacity > 0.0 {
        let energies: Vec<f64> = batteries
            .iter()
            .map(|battery| pct(battery) / 100.0 * battery.capacity_wh)
            .collect();
        py::sum(&energies) / capacity * 100.0
    } else {
        otherwise
    }
}

/// Returns the most energy batteries can hold at the end of the control horizon \[Wh\]:
/// the operating ceiling of the combined battery `pool` plus what each of `batteries` holds
/// above its own at the start.
///
/// Port of `terminalvalue.py:highest_soc_wh`.
#[must_use]
pub fn highest_soc_wh(pool: &StorageParams, batteries: &[StorageParams]) -> f64 {
    let above: Vec<f64> = batteries
        .iter()
        .map(|b| py::max(b.initial_soc_pct - b.max_soc_pct, 0.0) / 100.0 * b.capacity_wh)
        .collect();
    pool.max_soc_pct / 100.0 * pool.capacity_wh + py::sum(&above)
}

/// Combines house batteries and their inverters into one battery and one inverter.
///
/// Port of `terminalvalue.py:combine_batteries`.
///
/// One battery is returned unchanged with the inverter of battery 0. Several are summed:
/// capacities, powers and SoC limits in energy; efficiencies and storage cost are weighted
/// by capacity (inverter efficiencies, standby power and the reference load fraction of the
/// DC to AC curve by power). Efficiency curves, SoC power limits and charge levels are kept
/// only if all batteries agree on them, SoC power limits summed; otherwise constants are
/// used. The combined battery shaves peaks only if all do. The inverter of a battery is the
/// last one with its battery number (a Python dict by battery number).
///
/// The standby power is a mean because any discharge ends the standby of the one combined
/// inverter, while a real discharge ends only that of the inverters at work.
///
/// # Errors
///
/// - `ValueError("No battery to combine.")` without a battery.
/// - `KeyError` with the battery number for a battery without inverter.
/// - [`eos_models::Error::Undefined`] where `==` of tuples that hold NaN decides: Python
///   compares their items by identity first, which the values here do not record.
pub fn combine_batteries(
    batteries: &[StorageParams],
    inverters: &[InverterParams],
) -> Result<(StorageParams, InverterParams), Error> {
    if batteries.is_empty() {
        return Err(Error::value("No battery to combine."));
    }
    let mut by_battery: BTreeMap<Option<usize>, &InverterParams> = BTreeMap::new();
    for inverter in inverters {
        by_battery.insert(inverter.battery_index, inverter);
    }
    let unit_of = |index: usize| {
        by_battery
            .get(&Some(index))
            .copied()
            .ok_or_else(|| Error::Key(index.to_string()))
    };
    if batteries.len() == 1 {
        return Ok((batteries[0].clone(), unit_of(0)?.clone()));
    }
    let capacities: Vec<f64> = batteries.iter().map(|b| b.capacity_wh).collect();
    let capacity = py::sum(&capacities);
    let weights = weights_of(&capacities, capacity);
    let first = &batteries[0];
    let sum_of = |value: fn(&StorageParams) -> f64| {
        let values: Vec<f64> = batteries.iter().map(value).collect();
        py::sum(&values)
    };
    // The comparisons of the batteries come before the inverters are looked up: one that
    // depends on the identity of NaN items is reported after a `KeyError` of the lookup,
    // which Python raises whatever they gave.
    let rates_same = all_same(batteries, |a, b| {
        floats_equal(&a.charge_rates, &b.charge_rates)
    });
    let charge_limits: Vec<Option<&Vec<f64>>> = batteries
        .iter()
        .map(|b| b.charge_power_limit_w_by_soc.as_ref())
        .collect();
    let discharge_limits: Vec<Option<&Vec<f64>>> = batteries
        .iter()
        .map(|b| b.discharge_power_limit_w_by_soc.as_ref())
        .collect();
    let charging_same = all_same(batteries, |a, b| {
        curves_equal(
            a.charging_efficiency_curve.as_deref(),
            b.charging_efficiency_curve.as_deref(),
        )
    });
    let discharging_same = all_same(batteries, |a, b| {
        curves_equal(
            a.discharging_efficiency_curve.as_deref(),
            b.discharging_efficiency_curve.as_deref(),
        )
    });
    let units: Vec<&InverterParams> = (0..batteries.len())
        .map(unit_of)
        .collect::<Result<_, _>>()?;
    let charge_rates = if decided(rates_same)? {
        first.charge_rates.clone()
    } else {
        vec![0.0, 1.0]
    };
    let charging_curve = if decided(charging_same)? {
        first.charging_efficiency_curve.clone()
    } else {
        None
    };
    let discharging_curve = if decided(discharging_same)? {
        first.discharging_efficiency_curve.clone()
    } else {
        None
    };
    let combined = StorageParams {
        capacity_wh: capacity,
        initial_soc_pct: energy_share_pct(batteries, capacity, |b| b.initial_soc_pct, 0.0),
        min_soc_pct: energy_share_pct(batteries, capacity, |b| b.min_soc_pct, 0.0),
        max_soc_pct: energy_share_pct(batteries, capacity, |b| b.max_soc_pct, 100.0),
        charging_efficiency: weighted(&weights, batteries.iter().map(|b| b.charging_efficiency)),
        discharging_efficiency: weighted(
            &weights,
            batteries.iter().map(|b| b.discharging_efficiency),
        ),
        max_charge_power_w: sum_of(|b| b.max_charge_power_w),
        max_discharge_power_w: sum_of(|b| b.max_discharge_power_w),
        lcos_per_kwh: weighted(&weights, batteries.iter().map(|b| b.lcos_per_kwh)),
        charge_rates,
        peak_shaving: batteries.iter().all(|b| b.peak_shaving),
        charge_power_limit_w_by_soc: summed_table(&charge_limits),
        discharge_power_limit_w_by_soc: summed_table(&discharge_limits),
        charging_efficiency_curve: charging_curve,
        discharging_efficiency_curve: discharging_curve,
        ..first.clone()
    };
    let powers: Vec<f64> = units.iter().map(|u| u.max_power_w).collect();
    let power = py::sum(&powers);
    let power_weights = weights_of(&powers, power);
    let unit_list: Vec<InverterParams> = units.iter().map(|&u| u.clone()).collect();
    let dc_curve_same = decided(all_same(&unit_list, |a, b| {
        curves_equal(
            a.dc_to_ac_efficiency_curve.as_deref(),
            b.dc_to_ac_efficiency_curve.as_deref(),
        )
    }))?;
    let ac_curve_same = decided(all_same(&unit_list, |a, b| {
        curves_equal(
            a.ac_to_dc_efficiency_curve.as_deref(),
            b.ac_to_dc_efficiency_curve.as_deref(),
        )
    }))?;
    let ac_limits: Option<Vec<f64>> = units.iter().map(|u| u.max_ac_charge_power_w).collect();
    let first_unit = units[0];
    let inverter = InverterParams {
        max_power_w: power,
        battery_index: Some(0),
        dc_to_ac_efficiency: weighted(&power_weights, units.iter().map(|u| u.dc_to_ac_efficiency)),
        ac_to_dc_efficiency: weighted(&power_weights, units.iter().map(|u| u.ac_to_dc_efficiency)),
        dc_to_ac_efficiency_curve: if dc_curve_same {
            first_unit.dc_to_ac_efficiency_curve.clone()
        } else {
            None
        },
        ac_to_dc_efficiency_curve: if ac_curve_same {
            first_unit.ac_to_dc_efficiency_curve.clone()
        } else {
            None
        },
        max_ac_charge_power_w: ac_limits.map(|limits| py::sum(&limits)),
        ac_charge_limits_total_charge: units.iter().any(|u| u.ac_charge_limits_total_charge),
        dc_to_ac_efficiency_reference_load_fraction: weighted(
            &power_weights,
            units
                .iter()
                .map(|u| u.dc_to_ac_efficiency_reference_load_fraction),
        ),
        standby_power_w: weighted(&power_weights, units.iter().map(|u| u.standby_power_w)),
    };
    Ok((combined, inverter))
}
