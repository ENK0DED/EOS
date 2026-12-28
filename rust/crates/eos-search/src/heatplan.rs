//! The heat plan of a thermal device as the exact solution of a linear program.
//!
//! Port of `search/heatplan.py`. The program has the heat `Q[t]` and the epigraph `z[t]`
//! of the lower convex hull of the cost curve of every slot
//! ([`crate::dpkernel::thermal_cost_curve`]), the ramp `s[t]` priced with the start energy,
//! the temperatures of all states from the discretised dynamics, slacks for the comfort
//! band, the protection minimum and the end value of the stored heat, and the electric
//! power limit as rows. It is solved with `eos-linprog` (scipy's `linprog`, `method="highs"`);
//! every solve runs on the one worker thread of that crate, as on `_SOLVER_THREAD` of the
//! reference.
//!
//! The warnings the reference logs when it returns `None` are not ported.

use eos_linprog::{CsrMatrix, Entry, LinprogError, OptimizeResult, Options, Problem, linprog};
use eos_models::thermal::{
    ELECTRIC_LIMIT_TOLERANCE_W, RUN_TOLERANCE_W, ThermalParams, UNDER_TIER_WIDTHS_K, clip_heat_plan,
};
use eos_numeric::{NdArray, np, py};

use std::cell::RefCell;

use crate::Error;
use crate::broadcast;

/// Heat below this power counts as numerical dust of the solver and is set to 0 \[W\].
pub const DUST_HEAT_W: f64 = 1e-3;

/// Prices of the linear program, the keyword arguments of `plan_heat`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct HeatPrices {
    /// Price per Kelvin hour outside the comfort band \[EUR/Kh\].
    pub comfort_price: f64,
    /// Price per Kelvin hour below the protection minimum \[EUR/Kh\].
    pub protection_price: f64,
    /// End value per Wh of heat below the reference state \[EUR/Wh\].
    pub heat_value_per_wh: f64,
}

/// Returns the heat levels at which the cost curve of every slot is computed \[W\].
///
/// The levels of a slot are 0, half of the first operating heat, the operating points
/// and the midpoints between consecutive points; a slot where the heat pump must not run
/// has only 0. `levels` has shape `(slots, most levels)`, ascending per row and padded
/// with the last value; `counts` holds the number of levels of each slot.
///
/// `np.unique` sorts and drops equal neighbours. The values are 0 and heats above
/// [`RUN_TOLERANCE_W`] (NaN does not pass the filter, the halves and midpoints of such
/// heats are positive or infinite), so no NaN and no -0.0 meets the sort and the order of
/// equal values cannot show.
///
/// # Errors
///
/// `IndexError` if a slot that may run has no operating point above the tolerance
/// (`points[0]` of an empty array).
pub fn heat_levels(unit: &ThermalParams) -> Result<(NdArray<f64>, Vec<i64>), Error> {
    let limit = unit.heat_limit_w();
    let heat = unit.operating_heat_w();
    let width = heat.shape()[1];
    let mut rows: Vec<Vec<f64>> = Vec::with_capacity(unit.slots());
    for (slot, &top) in limit.iter().enumerate() {
        if top <= RUN_TOLERANCE_W {
            rows.push(vec![0.0]);
            continue;
        }
        let count = usize::try_from(unit.operating_count()[slot]).unwrap_or(0);
        let points: Vec<f64> = heat.as_slice()[slot * width..slot * width + count]
            .iter()
            .copied()
            .filter(|&point| point > RUN_TOLERANCE_W)
            .collect();
        let Some(&lowest) = points.first() else {
            return Err(Error::numpy_index(0, 0, 0));
        };
        let mut row = vec![0.0, 0.5 * lowest];
        row.extend_from_slice(&points);
        row.extend(points.windows(2).map(|pair| 0.5 * (pair[1] + pair[0])));
        row.sort_by(f64::total_cmp);
        row.dedup_by(|later, earlier| later == earlier);
        rows.push(row);
    }
    let counts: Vec<i64> = rows.iter().map(|row| row.len() as i64).collect();
    let most = rows.iter().map(Vec::len).max().unwrap_or(0);
    if rows.is_empty() {
        // `counts.max()` of an empty array
        return Err(Error::value(
            "zero-size array to reduction operation maximum which has no identity",
        ));
    }
    let mut levels = vec![0.0; rows.len() * most];
    for (slot, row) in rows.iter().enumerate() {
        let target = &mut levels[slot * most..(slot + 1) * most];
        target[..row.len()].copy_from_slice(row);
        let last = row[row.len() - 1];
        target[row.len()..].fill(last);
    }
    let levels = NdArray::from_vec(&[rows.len(), most], levels).expect("shape of the data");
    Ok((levels, counts))
}

/// Returns the heat of the first operating point with heat of every slot \[W\].
///
/// Port of `heatplan.py:first_heat_w`. Without a minimum modulation map the table of a slot
/// starts at 0 W. The scale of the run time in the program is then the next point. A slot
/// without any heat gets the tolerance [`RUN_TOLERANCE_W`].
#[must_use]
pub fn first_heat_w(unit: &ThermalParams) -> Vec<f64> {
    let heat = unit.operating_heat_w();
    let width = heat.shape()[1];
    (0..unit.slots())
        .map(|slot| {
            let count = usize::try_from(unit.operating_count()[slot]).unwrap_or(0);
            heat.as_slice()[slot * width..slot * width + count]
                .iter()
                .copied()
                .find(|&point| point > RUN_TOLERANCE_W)
                .unwrap_or(RUN_TOLERANCE_W)
        })
        .collect()
}

/// Returns the vertices (ascending in x) of the lower convex hull of the points `(x, y)`.
///
/// Points are taken in the order of a stable argsort of `x` (NaN last). A point within
/// 1e-12 of the last vertex in x replaces it only if it is lower; a vertex is dropped
/// while the cross product of the last two vertices and the point is `<= 0`.
///
/// # Errors
///
/// `IndexError` if `y` is shorter than `x` where an index of `x` reaches past it.
pub fn lower_hull(x: &[f64], y: &[f64]) -> Result<Vec<(f64, f64)>, Error> {
    let mut hull: Vec<(f64, f64)> = Vec::new();
    for index in np::argsort_stable(x) {
        let Some(&height) = y.get(index) else {
            return Err(Error::numpy_position(index, 0, y.len()));
        };
        let point = (x[index], height);
        if let Some(last) = hull.last_mut()
            && (point.0 - last.0).abs() < 1e-12
        {
            if point.1 < last.1 {
                *last = point;
            }
            continue;
        }
        while hull.len() >= 2 {
            let (before, last) = (hull[hull.len() - 2], hull[hull.len() - 1]);
            let cross = (last.0 - before.0) * (point.1 - before.1)
                - (last.1 - before.1) * (point.0 - before.0);
            if cross <= 0.0 {
                hull.pop();
            } else {
                break;
            }
        }
        hull.push(point);
    }
    Ok(hull)
}

/// Returns `(slope, intercept)` of the segments of a hull.
///
/// # Errors
///
/// `ZeroDivisionError` for two vertices with the same x (Python's float division); a
/// hull of [`lower_hull`] has none.
pub fn hull_segments(hull: &[(f64, f64)]) -> Result<Vec<(f64, f64)>, Error> {
    hull.windows(2)
        .map(|pair| {
            let (first, second) = (pair[0], pair[1]);
            let slope = py::true_div(second.1 - first.1, second.0 - first.0)?;
            Ok((slope, first.1 - slope * first.0))
        })
        .collect()
}

/// Rows of a sparse constraint matrix with their right hand sides, `_Rows` of the
/// reference. The entries keep the order they were added in: `CsrMatrix::from_entries`
/// builds the matrix as scipy's `csr_matrix((value, (row, column)))` does.
#[derive(Debug, Default)]
struct Rows {
    entries: Vec<Entry>,
    rhs: Vec<f64>,
}

impl Rows {
    fn add(&mut self, entries: &[(usize, f64)], rhs: f64) {
        let row = self.rhs.len() as i64;
        self.entries
            .extend(entries.iter().map(|&(column, value)| Entry {
                row,
                column: column as i64,
                value,
            }));
        self.rhs.push(rhs);
    }

    fn matrix(&self, columns: usize) -> Result<CsrMatrix, Error> {
        CsrMatrix::from_entries(&self.entries, self.rhs.len(), columns)
            .map_err(|error| Error::value(error.to_string()))
    }
}

/// Returns the end of the numpy slice `[:stop]` of an axis of `size`.
fn slice_stop(stop: i64, size: usize) -> usize {
    let size_signed = size as i64;
    let stop = if stop < 0 { stop + size_signed } else { stop };
    stop.clamp(0, size_signed) as usize
}

/// Returns a numpy index of an axis of `size`, negative indices from the end.
fn axis_index(index: i64, axis: usize, size: usize) -> Result<usize, Error> {
    let wrapped = if index < 0 {
        index + size as i64
    } else {
        index
    };
    if (0..size as i64).contains(&wrapped) {
        Ok(wrapped as usize)
    } else {
        Err(Error::numpy_index(index, axis, size))
    }
}

/// What became of a heat plan. The reference returns `None` for all but a plan and only
/// logs the reason; [`solve_heat`] keeps it, so that a replay proves the status.
#[derive(Debug, Clone, PartialEq)]
pub enum HeatOutcome {
    /// No slot may run: no program.
    NeverRuns,
    /// An input of the program is not finite: not solved.
    NotFinite,
    /// `linprog` failed: the class of the Python exception and its message.
    SolverError {
        /// Class of the exception.
        class: &'static str,
        /// Message of the exception.
        message: String,
    },
    /// `linprog` returned.
    Solved {
        /// Status of the solver, 0 for an optimum.
        status: i64,
        /// Message of the solver.
        message: String,
        /// `(heat, clipped)` for status 0 with a solution, else `None`.
        plan: Option<(Vec<f64>, usize)>,
    },
}

impl HeatOutcome {
    /// Returns the plan, what `plan_heat` of the reference returns.
    #[must_use]
    pub fn into_plan(self) -> Option<(Vec<f64>, usize)> {
        match self {
            Self::Solved { plan, .. } => plan,
            _ => None,
        }
    }
}

/// Returns the heat plan that minimises the linear program of the module \[W\].
///
/// Port of `heatplan.py:plan_heat`, see [`solve_heat`].
///
/// # Errors
///
/// Those of [`solve_heat`].
pub fn plan_heat(
    unit: &ThermalParams,
    levels: &NdArray<f64>,
    counts: &[i64],
    curve: &NdArray<f64>,
    prices: &HeatPrices,
    time_limit_s: Option<f64>,
) -> Result<Option<(Vec<f64>, usize)>, Error> {
    let outcome = solve_heat(unit, levels, counts, curve, prices, time_limit_s)?;
    const MODULE: &str = "optimization.search.heatplan";
    match &outcome {
        HeatOutcome::NotFinite => eos_log::warning!(
            MODULE,
            "The heat plan of {} could not be computed (non-finite input); the plan is kept.",
            unit.name()
        ),
        HeatOutcome::SolverError { class, message } => eos_log::warning!(
            MODULE,
            "The heat plan of {} could not be computed ({class}: {message}); the plan is kept.",
            unit.name()
        ),
        HeatOutcome::Solved {
            status,
            message,
            plan: None,
        } => eos_log::warning!(
            MODULE,
            "The heat plan of {} could not be computed (solver status {status}: {message}); \
             the plan is kept.",
            unit.name()
        ),
        _ => {}
    }
    Ok(outcome.into_plan())
}

/// Returns Python's `TypeError` of `float(x)` for a numpy array with dimensions.
fn scalar_of_array() -> Error {
    Error::Type("only 0-dimensional arrays can be converted to Python scalars".to_owned())
}

/// Returns the number of elements of an array of `shape` (the shape of an existing array:
/// without a zero length the product fits).
fn elements(shape: &[usize]) -> usize {
    if shape.contains(&0) {
        0
    } else {
        shape.iter().product()
    }
}

/// Returns what `lower_hull(levels[slot, :n_levels], no_start)` gives where `levels` has
/// more than two dimensions or `curve` more than three: no hull if there are no levels;
/// else the first point fails. `x` holds the levels of the slot for a two-dimensional
/// `levels`, else the elements of `levels[slot, 0]` (none for no levels); `level_stop` and
/// `curve_stop` are the lengths of the two slices.
///
/// The first point is `(float(x[index]), float(y[index]))` for the first `index` of
/// `np.argsort(x, kind="stable")`. For `x` of more than one dimension that is the argsort
/// of its last axis, and the first index row is a permutation of that axis (its first
/// row of `x[0]`): numpy's `IndexError` for its first value from the length of `x` on,
/// else `x[index]` has dimensions. For `x` of one dimension, `y[index]` is checked against
/// the length of `y`, then has dimensions.
fn higher_rank_hull(
    level_shape: &[usize],
    x: &[f64],
    level_stop: usize,
    curve_stop: usize,
) -> Result<Vec<(f64, f64)>, Error> {
    if level_stop == 0 {
        return Ok(Vec::new());
    }
    if level_shape.len() > 2 {
        let last = level_shape[level_shape.len() - 1];
        if last > 0 && !x.is_empty() {
            let order = np::argsort_stable(&x[..last]);
            if let Some(&outside) = order.iter().find(|&&index| index >= level_stop) {
                return Err(Error::numpy_position(outside, 0, level_stop));
            }
        }
        return Err(scalar_of_array());
    }
    // `x` has one dimension, `y` more.
    let index = np::argsort_stable(x)[0];
    if index >= curve_stop {
        return Err(Error::numpy_position(index, 0, curve_stop));
    }
    Err(scalar_of_array())
}

/// Returns `max(curve[slot, top, 1] - curve[slot, top, 0], 0.0)` as an element of the
/// cost: for a curve of three dimensions Python's `max` of two floats. A curve of more
/// dimensions gives arrays: `0.0 > a` is an array whose truth value numpy refuses unless
/// it has one element, and an array that `max` keeps does not fit an element of the cost.
fn start_price(rank: usize, energy: &[f64], no_start: &[f64]) -> Result<f64, Error> {
    if rank == 3 {
        return Ok(py::max(energy[0] - no_start[0], 0.0));
    }
    match energy.len() {
        0 => Err(Error::value(
            "The truth value of an empty array is ambiguous. Use `array.size > 0` to check \
             that an array is not empty.",
        )),
        1 => {
            if 0.0 > energy[0] - no_start[0] {
                Ok(0.0)
            } else {
                Err(Error::value("setting an array element with a sequence."))
            }
        }
        _ => Err(Error::value(
            "The truth value of an array with more than one element is ambiguous. Use a.any() \
             or a.all()",
        )),
    }
}

/// Solves the linear program of the module for the heat plan \[W\].
///
/// `levels` are the `(slots, levels)` heat levels of the cost curve ([`heat_levels`]),
/// `counts` the number of levels per slot and `curve` the `(slots, levels, 2)` cost of the
/// house ([`crate::dpkernel::thermal_cost_curve`]). `time_limit_s` is the time the solver
/// may take, at least 1 ms; `None` for no limit.
///
/// The plan of a solve with status 0 is `(heat, clipped)`: the heat per slot cut back to
/// what the device can do ([`clip_heat_plan`]) and the number of slots that cut changed.
/// There is none if the device can never run, an input of the program is not finite, the
/// solver fails (an error of `linprog`, caught as the reference catches every exception
/// of the solve) or ends with a status other than 0 or without a solution.
///
/// # Errors
///
/// numpy's errors where `levels`, `counts` or `curve` lack a slot, a level or a dimension
/// the reference indexes, per slot in the order of the reference: `counts[slot]`, then
/// `levels[slot, :n]`, `curve[slot, :n, 0]` and `curve[slot, 0, 0]` (the number of
/// indices, then each index in the order of the axes; a slice is cut as numpy cuts it),
/// and `curve[slot, n - 1, 1]` of a slot that may run (below -2^63 `n - 1` is no index).
/// Arrays of more dimensions fail as in the reference: `TypeError` of `float` for the
/// first point of the hull, numpy's `ValueError`s of the start price of a slot without
/// levels. Then the errors of [`lower_hull`], [`hull_segments`], numpy's `ValueError` of
/// `np.clip` for a solution whose part of the heat is neither one value nor one per slot
/// (only a stand-in of [`solve_heat_with`] answers one), and those of
/// [`clip_heat_plan`]. The `ValueError` of a device without its
/// protection minimum or fixed power cannot occur: [`ThermalParams`] always has both.
pub fn solve_heat(
    unit: &ThermalParams,
    levels: &NdArray<f64>,
    counts: &[i64],
    curve: &NdArray<f64>,
    prices: &HeatPrices,
    time_limit_s: Option<f64>,
) -> Result<HeatOutcome, Error> {
    solve_heat_with(
        unit,
        levels,
        counts,
        curve,
        prices,
        time_limit_s,
        &mut |problem, options| {
            SOLVER_OPTIONS.with(|observer| {
                if let Some(observer) = observer.borrow_mut().as_mut() {
                    observer(options);
                }
            });
            linprog(problem, options)
        },
    )
}

/// What [`observe_solver_options`] gives the options of a solve to.
type OptionsObserver = Box<dyn FnMut(&Options)>;

thread_local! {
    /// The observer of the options [`solve_heat`] passes to `linprog` on this thread.
    static SOLVER_OPTIONS: RefCell<Option<OptionsObserver>> = const { RefCell::new(None) };
}

/// Removes the observer of [`observe_solver_options`] and puts back the one before, also
/// when the body panics.
struct Restore(Option<OptionsObserver>);

impl Drop for Restore {
    fn drop(&mut self) {
        let previous = self.0.take();
        SOLVER_OPTIONS.with(|observer| *observer.borrow_mut() = previous);
    }
}

/// Runs `body` while `observer` gets the options of every `linprog` solve that
/// [`solve_heat`] starts on this thread, right before the solve: what reaches the solver
/// on the path of the search, which a test cannot see in the plan (a time limit that is
/// not hit). The observer must not solve a heat plan itself.
pub fn observe_solver_options<R>(
    observer: impl FnMut(&Options) + 'static,
    body: impl FnOnce() -> R,
) -> R {
    let previous = SOLVER_OPTIONS.with(|cell| cell.replace(Some(Box::new(observer))));
    let _restore = Restore(previous);
    body()
}

/// The solver of [`solve_heat_with`]: `linprog` of `eos-linprog`, or a stand-in.
pub type Solver<'s> =
    dyn FnMut(&Problem<'_>, &Options) -> Result<OptimizeResult, LinprogError> + 's;

/// Returns [`solve_heat`] with `solver` in place of `linprog`.
///
/// A stand-in answers what HiGHS answers only under conditions a test cannot set: status 1
/// of a time limit, which a solve reaches or not depending on the speed of the machine.
/// The program and the options are those [`solve_heat`] passes to `linprog`.
///
/// # Errors
///
/// Those of [`solve_heat`].
pub fn solve_heat_with(
    unit: &ThermalParams,
    levels: &NdArray<f64>,
    counts: &[i64],
    curve: &NdArray<f64>,
    prices: &HeatPrices,
    time_limit_s: Option<f64>,
    solver: &mut Solver<'_>,
) -> Result<HeatOutcome, Error> {
    let slots = unit.slots();
    let states = unit.states();
    let top = unit.heat_limit_w();
    if !top.iter().any(|&value| value > RUN_TOLERANCE_W) {
        return Ok(HeatOutcome::NeverRuns);
    }
    let hours = unit.slot_hours();
    let protection = unit.protection_min_c();
    let fixed = unit.fixed_power_w();
    let limit_w = unit.max_electric_power_w();
    let (q0, z0, s0, un0, ov0, pr0, un1, un2) = (
        0,
        slots,
        2 * slots,
        3 * slots,
        4 * slots,
        5 * slots,
        6 * slots,
        7 * slots,
    );
    let tiered = unit.tiered();
    let t0 = (if tiered { 8 } else { 6 }) * slots;
    let short0 = t0 + states * slots;
    let count = short0 + states;
    let mut cost = vec![0.0; count];
    let mut lower = vec![0.0; count];
    let mut upper = vec![f64::INFINITY; count];
    lower[z0..z0 + slots].fill(f64::NEG_INFINITY);
    lower[t0..short0].fill(f64::NEG_INFINITY);
    if tiered {
        upper[un0..un0 + slots].fill(UNDER_TIER_WIDTHS_K[0]);
        upper[un1..un1 + slots].fill(UNDER_TIER_WIDTHS_K[1]);
    }
    let mut inequality = Rows::default();
    let mut equality = Rows::default();
    let scalars = unit.running_auxiliary_power_w();
    let heat = unit.operating_heat_w();
    let electric = unit.operating_electric_w();
    let points = heat.shape()[1];
    if points == 0 {
        return Err(Error::numpy_index(0, 1, 0));
    }
    let first = first_heat_w(unit);
    let (a, b, e) = (unit.dynamics_a(), unit.dynamics_b(), unit.dynamics_e());
    let weight = unit.under_weight();
    let level_shape = levels.shape();
    let curve_shape = curve.shape();
    // The elements of `levels[slot, level]` and of `curve[slot, level, part]`: 1 for the
    // ranks the reference is written for.
    let level_rest = elements(&level_shape[level_shape.len().min(2)..]);
    let curve_rest = elements(&curve_shape[curve_shape.len().min(3)..]);
    let curve_part = |slot: usize, level: usize, part: usize| -> &[f64] {
        let start = ((slot * curve_shape[1] + level) * curve_shape[2] + part) * curve_rest;
        &curve.as_slice()[start..start + curve_rest]
    };
    for slot in 0..slots {
        let n_levels = *counts
            .get(slot)
            .ok_or_else(|| Error::numpy_position(slot, 0, counts.len()))?;
        // `levels[slot, :n_levels]`
        if level_shape.len() < 2 {
            return Err(broadcast::too_many_indices(level_shape.len(), 2));
        }
        if slot >= level_shape[0] {
            return Err(Error::numpy_position(slot, 0, level_shape[0]));
        }
        let level_stop = slice_stop(n_levels, level_shape[1]);
        // `curve[slot, :n_levels, 0] - curve[slot, 0, 0]`
        if curve_shape.len() < 3 {
            return Err(broadcast::too_many_indices(curve_shape.len(), 3));
        }
        if slot >= curve_shape[0] {
            return Err(Error::numpy_position(slot, 0, curve_shape[0]));
        }
        if curve_shape[2] == 0 {
            return Err(Error::numpy_index(0, 2, 0));
        }
        if curve_shape[1] == 0 {
            return Err(Error::numpy_index(0, 1, 0));
        }
        let curve_stop = slice_stop(n_levels, curve_shape[1]);
        let runnable = top[slot] > RUN_TOLERANCE_W
            && (!limit_w.is_finite() || fixed[slot] <= limit_w + ELECTRIC_LIMIT_TOLERANCE_W);
        upper[q0 + slot] = if runnable { top[slot] } else { 0.0 };
        cost[z0 + slot] = 1.0;
        let hull = if level_shape.len() == 2 && curve_shape.len() == 3 {
            let start = slot * level_shape[1];
            let slot_levels = &levels.as_slice()[start..start + level_stop];
            let base = curve_part(slot, 0, 0)[0];
            let no_start: Vec<f64> = (0..curve_stop)
                .map(|level| curve_part(slot, level, 0)[0] - base)
                .collect();
            lower_hull(slot_levels, &no_start)?
        } else {
            let start = slot * level_shape[1] * level_rest;
            // The levels of the slot, or for more dimensions the elements of the first.
            let length = if level_shape.len() == 2 {
                level_stop
            } else {
                level_stop.min(1) * level_rest
            };
            higher_rank_hull(
                level_shape,
                &levels.as_slice()[start..start + length],
                level_stop,
                curve_stop,
            )?
        };
        if hull.len() == 1 {
            inequality.add(&[(z0 + slot, -1.0)], -hull[0].1);
        }
        for (slope, intercept) in hull_segments(&hull)? {
            inequality.add(&[(q0 + slot, slope), (z0 + slot, -1.0)], -intercept);
        }
        upper[s0 + slot] = top[slot] / first[slot];
        if runnable {
            // `n_levels - 1` of a Python int: below -2^63 it is no index of numpy.
            let top_level = n_levels.checked_sub(1).ok_or_else(|| {
                Error::index(
                    "only integers, slices (`:`), ellipsis (`...`), numpy.newaxis (`None`) and \
                     integer or boolean arrays are valid indices",
                )
            })?;
            let top_level = axis_index(top_level, 1, curve_shape[1])?;
            if curve_shape[2] < 2 {
                return Err(Error::numpy_index(1, 2, curve_shape[2]));
            }
            // The price of the energy of a full start, per unit ramp (energy only costs).
            cost[s0 + slot] = start_price(
                curve_shape.len(),
                curve_part(slot, top_level, 1),
                curve_part(slot, top_level, 0),
            )?;
            let start_w = (unit.startup_energy_wh()
                + unit.startup_warmup_s() / 3600.0 * electric.as_slice()[slot * points])
                / hours[slot];
            // Ramp: s[t] >= Q[t] / Q_first[t] - Q[t-1] / Q_first[t-1].
            let mut entries = vec![(q0 + slot, 1.0 / first[slot]), (s0 + slot, -1.0)];
            let mut right = 0.0;
            if slot == 0 {
                right = if unit.initial_running() { 1.0 } else { 0.0 };
            } else if top[slot - 1] > RUN_TOLERANCE_W {
                entries.push((q0 + slot - 1, -1.0 / first[slot - 1]));
            }
            inequality.add(&entries, right);
            if limit_w.is_finite() {
                let count_points = usize::try_from(unit.operating_count()[slot]).unwrap_or(0);
                let row = slot * points..slot * points + count_points;
                let points_x: Vec<f64> = std::iter::once(0.0)
                    .chain(heat.as_slice()[row.clone()].iter().copied())
                    .collect();
                let points_y: Vec<f64> = std::iter::once(0.0)
                    .chain(electric.as_slice()[row].iter().copied())
                    .collect();
                for (slope, intercept) in hull_segments(&lower_hull(&points_x, &points_y)?)? {
                    inequality.add(
                        &[
                            (q0 + slot, slope + scalars / first[slot]),
                            (s0 + slot, start_w),
                        ],
                        limit_w - fixed[slot] - intercept,
                    );
                }
            }
        }
        // Dynamics: T[i, t] = sum_j A[t, i, j] T[j, t-1] + B[t, i] Q[t] + E[t, i] T_out[t].
        for state in 0..states {
            let mut entries = vec![
                (t0 + state * slots + slot, 1.0),
                (q0 + slot, -b.as_slice()[slot * states + state]),
            ];
            let mut right = e.as_slice()[slot * states + state] * unit.outdoor_c()[slot];
            for other in 0..states {
                let factor = a.as_slice()[(slot * states + state) * states + other];
                if slot == 0 {
                    right += factor * unit.initial_temperature_c()[other];
                } else {
                    entries.push((t0 + other * slots + slot - 1, -factor));
                }
            }
            equality.add(&entries, right);
        }
        // Comfort band of the next slot holds the room at the end of this one.
        let band = py::min(slot + 1, slots - 1);
        let room = t0 + slot;
        let mut under = vec![(un0 + slot, -1.0)];
        if tiered {
            under.extend([(un1 + slot, -1.0), (un2 + slot, -1.0)]);
        }
        let mut entries = vec![(room, -1.0)];
        entries.extend_from_slice(&under);
        inequality.add(&entries, -unit.comfort_min_c()[band]);
        inequality.add(
            &[(room, 1.0), (ov0 + slot, -1.0)],
            unit.comfort_max_c()[band],
        );
        if protection[band].is_finite() {
            inequality.add(&[(room, -1.0), (pr0 + slot, -1.0)], -protection[band]);
        }
        for (tier, &(variable, _)) in under.iter().enumerate() {
            cost[variable] =
                hours[slot] * prices.comfort_price * weight.as_slice()[band * 3 + tier];
        }
        cost[ov0 + slot] = hours[slot] * prices.comfort_price;
        cost[pr0 + slot] = hours[slot] * prices.protection_price;
    }
    for state in 0..states {
        let capacity = unit.capacity_wh_per_k()[state];
        inequality.add(
            &[
                (t0 + state * slots + slots - 1, -capacity),
                (short0 + state, -1.0),
            ],
            -unit.reference_temperature_c()[state] * capacity,
        );
        // a heat deficit never earns
        cost[short0 + state] = py::max(prices.heat_value_per_wh, 0.0);
    }
    let (matrix_ub, matrix_eq) = (inequality.matrix(count)?, equality.matrix(count)?);
    let all_finite = |values: &[f64]| values.iter().all(|value| value.is_finite());
    let finite = all_finite(&cost)
        && all_finite(&inequality.rhs)
        && all_finite(&equality.rhs)
        && all_finite(matrix_ub.data())
        && all_finite(matrix_eq.data());
    if !finite {
        return Ok(HeatOutcome::NotFinite);
    }
    let bounds: Vec<[f64; 2]> = lower
        .iter()
        .zip(&upper)
        .map(|(&low, &high)| [low, high])
        .collect();
    let problem = Problem {
        c: &cost,
        a_ub: &matrix_ub,
        b_ub: &inequality.rhs,
        a_eq: &matrix_eq,
        b_eq: &equality.rhs,
        bounds: &bounds,
    };
    let options = Options {
        time_limit: time_limit_s.map(|limit| py::max(limit, 1e-3)),
    };
    // the solver must not cancel the planning of the other devices
    let result = match solver(&problem, &options) {
        Ok(result) => result,
        Err(error) => {
            return Ok(HeatOutcome::SolverError {
                class: error.python_type(),
                message: error.to_string(),
            });
        }
    };
    let (status, message) = (result.status, result.message);
    let Some(x) = result.x.filter(|_| status == 0) else {
        return Ok(HeatOutcome::Solved {
            status,
            message,
            plan: None,
        });
    };
    // np.clip(result.x[q0 : q0 + slots], 0.0, top): the slice ends with the solution, and
    // np.clip broadcasts it with the limits (one value counts for every slot).
    let part = &x[q0.min(x.len())..(q0 + slots).min(x.len())];
    let Ok(length) = broadcast::length1(part.len(), top.len()) else {
        return Err(Error::value(format!(
            "operands could not be broadcast together with shapes ({},) () ({},) ",
            part.len(),
            top.len()
        )));
    };
    let heat: Vec<f64> = (0..length)
        .map(|position| {
            let (value, high) = (
                broadcast::at1(part, position),
                broadcast::at1(&top, position),
            );
            np::clip_arrays(value, 0.0, high)
        })
        .map(|value| if value < DUST_HEAT_W { 0.0 } else { value })
        .collect();
    let clipped = clip_heat_plan(unit, &heat)?;
    let changed = clipped
        .iter()
        .zip(&heat)
        .filter(|&(&after, &before)| (after - before).abs() > 1e-6)
        .count();
    Ok(HeatOutcome::Solved {
        status,
        message,
        plan: Some((clipped, changed)),
    })
}
