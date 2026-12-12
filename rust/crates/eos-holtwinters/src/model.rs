//! Holt-Winters exponential smoothing with an additive seasonal component and no trend.
//!
//! Port of `statsmodels/tsa/holtwinters/model.py:ExponentialSmoothing` and of
//! `results.py:HoltWintersResults.forecast` of statsmodels 0.15.0 for
//! `ExponentialSmoothing(endog, seasonal="add", seasonal_periods=m).fit().forecast(steps)`:
//! estimated initial values, a grid search for the start of the smoothing parameters and
//! L-BFGS-B on the sum of squared errors. Golden cases: `holtwinters/brute/setup_brute` and
//! `holtwinters/priceabc/fit_trace`.

use eos_numeric::{np, py};

use crate::error::{DataType, Error, KeyError, MemoryError, ValueError};
use crate::initialization::{Initial, initialization_heuristic, initialization_simple};
use crate::minimize::{OptimizeResult, Options, minimize_lbfgsb};
use crate::smoothers::{
    Bounds, HoltWintersArgs, sum_of_squared_errors, to_restricted, to_unrestricted,
};

/// The bounds statsmodels gives the smoothing parameters (`_construct_bounds`).
const SMOOTHING_BOUNDS: Bounds = [[0.0, 1.0], [0.0, 1.0], [0.0, 1.0]];

/// Returns `ExponentialSmoothing._setup_brute(sel, bounds, alpha)` for a model whose
/// smoothing level and seasonal smoothing are estimated: the grid of `(alpha, gamma)` the
/// fit tries as start values.
///
/// 43 levels from 0.5 % to 99.5 % of their bounds, and for each level up to 43 seasonal
/// values from their lower bound to `min(upper bound, 1 - alpha)`.
#[must_use]
pub fn setup_brute(bounds: &Bounds) -> Vec<[f64; 2]> {
    const NS: usize = 87 / 2;
    let step = 0.005 * (bounds[0][1] - bounds[0][0]);
    let points = np::linspace(bounds[0][0] + step, bounds[0][1] - step, NS);
    let mut combined = Vec::new();
    for a in points {
        let g_lb = bounds[2][0];
        let g_ub = py::min(bounds[2][1], 1.0 - a);
        if g_lb > g_ub {
            continue;
        }
        #[allow(clippy::cast_precision_loss)]
        let scaled = (NS as f64 * (1.0 - a).sqrt()).ceil();
        let ng = py::int(scaled)
            .and_then(|count| usize::try_from(count).ok())
            .unwrap_or(0);
        combined.extend(np::linspace(g_lb, g_ub, ng).into_iter().map(|g| [a, g]));
    }
    combined
}

/// `ExponentialSmoothing(endog, seasonal="add", seasonal_periods=m)` with estimated
/// initial values.
#[derive(Clone, Debug)]
pub struct ExponentialSmoothing {
    y: Vec<f64>,
    m: usize,
    initial: Initial,
}

/// What a fit went through, to locate a difference to the reference.
#[derive(Clone, Debug, PartialEq)]
pub struct FitDetails {
    /// The start vector of the minimizer: smoothing level and seasonal smoothing in the
    /// unrestricted space, the initial level and the initial seasonal values.
    pub start: Vec<f64>,
    /// The whole parameter vector of the smoother when the minimizer starts
    /// (`HoltWintersArgs.p`): alpha, beta, gamma, level, trend, phi and the seasonal values,
    /// with NaN for the trend parts and 1.0 for phi.
    pub parameters: Vec<f64>,
    /// The result of the minimizer, before its smoothing parameters are transformed back.
    pub optimum: OptimizeResult,
    /// The objective after each iteration of the minimizer.
    pub iteration_objectives: Vec<f64>,
}

/// A fitted model, `HoltWintersResults`.
#[derive(Clone, Debug, PartialEq)]
pub struct HoltWintersResults {
    y: Vec<f64>,
    m: usize,
    /// The smoothing level alpha.
    pub smoothing_level: f64,
    /// The seasonal smoothing gamma.
    pub smoothing_seasonal: f64,
    /// The fitted initial level.
    pub initial_level: f64,
    /// The fitted initial seasonal values.
    pub initial_seasons: Vec<f64>,
    /// What the fit went through.
    pub details: FitDetails,
}

impl ExponentialSmoothing {
    /// Sets up the model and its initial values (`__init__` and `_initialize`): the simple
    /// method for fewer than `10 + 2 * (m // 2)` values, else the heuristic one.
    ///
    /// # Errors
    ///
    /// [`ValueError::SeasonalPeriods`] for a period below 2, and the errors of
    /// [`initialization_simple`] and [`initialization_heuristic`].
    pub fn new(endog: &[f64], seasonal_periods: i64) -> Result<Self, ValueError> {
        let m = match usize::try_from(seasonal_periods) {
            Ok(m) if m > 1 => m,
            _ => return Err(ValueError::SeasonalPeriods),
        };
        let initial = if endog.len() < (m / 2 * 2).saturating_add(10) {
            initialization_simple(endog, m)?
        } else {
            initialization_heuristic(endog, m)?
        };
        Ok(Self {
            y: endog.to_vec(),
            m,
            initial,
        })
    }

    /// Returns the initial level and seasonal values the fit starts from.
    #[must_use]
    pub fn initial(&self) -> &Initial {
        &self.initial
    }

    /// Which of the parameters (alpha, beta, gamma, level, trend, phi, seasonal values)
    /// are estimated.
    fn selection(&self) -> Vec<bool> {
        let mut sel = vec![true, false, true, true, false, false];
        sel.resize(6 + self.m, true);
        sel
    }

    /// Returns the sum of squared errors at `x`, the vector the minimizer varies (see
    /// [`FitDetails::start`]).
    ///
    /// # Panics
    ///
    /// If `x` does not have `3 + m` entries.
    #[must_use]
    pub fn objective(&self, x: &[f64]) -> f64 {
        assert!(x.len() == 3 + self.m, "x needs 3 + {} entries", self.m);
        let mut p = vec![f64::NAN; 6 + self.m];
        p[5] = 1.0;
        let mut hw_args =
            HoltWintersArgs::new(self.selection(), p, SMOOTHING_BOUNDS, &self.y, self.m, true);
        sum_of_squared_errors(x, &mut hw_args)
    }

    /// Fits the model: `fit()` with its defaults (`_optimize_parameters`).
    ///
    /// The start of the smoothing parameters is the best point of the grid of
    /// [`setup_brute`]; then L-BFGS-B varies them (transformed to `[0, 1]`) together with
    /// the initial level and the initial seasonal values. A minimizer that does not
    /// converge is no error: statsmodels warns and takes its last point.
    ///
    /// # Errors
    ///
    /// The errors of [`minimize_lbfgsb`], which do not occur for bounds as they are here.
    ///
    /// # Panics
    ///
    /// If the series is empty.
    pub fn fit(&self) -> Result<HoltWintersResults, Error> {
        let m = self.m;
        let mut params = vec![0.0; 6 + m];
        #[allow(clippy::cast_precision_loss)]
        let init_alpha = 0.5 / m.max(1) as f64;
        let init_gamma = 0.05 * (1.0 - init_alpha);
        // beta and the initial trend are None, which numpy stores as NaN; phi is 1.0 for a
        // model without damping (`fit` sets it, `_optimize_parameters` keeps it). The
        // smoother without trend does not read it.
        params[..6].copy_from_slice(&[
            init_alpha,
            f64::NAN,
            init_gamma,
            self.initial.level,
            f64::NAN,
            1.0,
        ]);
        params[6..].copy_from_slice(&self.initial.seasonal);
        let sel = self.selection();
        let bounds = SMOOTHING_BOUNDS;

        // `_get_starting_values`: the best point of the grid, the first one for ties and
        // for values that are not numbers.
        let mut sv_sel = vec![false; 6 + m];
        sv_sel[0] = true;
        sv_sel[2] = true;
        let mut hw_args = HoltWintersArgs::new(sv_sel, params, bounds, &self.y, m, false);
        let points = setup_brute(&bounds);
        let mut best_val = f64::INFINITY;
        let mut best_params = points[0];
        for point in &points {
            let val = sum_of_squared_errors(point, &mut hw_args);
            if val < best_val {
                best_params = *point;
                best_val = val;
            }
        }
        hw_args.p[0] = best_params[0];
        hw_args.p[2] = best_params[1];

        // The bounds of the selected parameters; `_enforce_bounds` moves a start value
        // that sits on a bound inside by 0.01 % of the range (100 for an open side).
        let mut lb = vec![f64::NEG_INFINITY; 3 + m];
        let mut ub = vec![f64::INFINITY; 3 + m];
        lb[..2].fill(0.0);
        ub[..2].fill(1.0);
        let mut initial_p: Vec<f64> = hw_args
            .p
            .iter()
            .zip(&sel)
            .filter(|&(_, &selected)| selected)
            .map(|(&p, _)| p)
            .collect();
        for i in 0..initial_p.len() {
            if initial_p[i] <= lb[i] {
                let upper = if ub[i].is_finite() { ub[i] } else { 100.0 };
                initial_p[i] = lb[i] + 1e-4 * (upper - lb[i]);
            }
        }
        for i in 0..initial_p.len() {
            if initial_p[i] >= ub[i] {
                let lower = if lb[i].is_finite() { lb[i] } else { -100.0 };
                initial_p[i] = ub[i] - 1e-4 * (ub[i] - lower);
            }
        }
        hw_args.p[0] = initial_p[0];
        hw_args.p[2] = initial_p[1];
        hw_args.p[3] = initial_p[2];
        hw_args.p[6..].copy_from_slice(&initial_p[3..]);
        let (alpha, _, gamma) = to_unrestricted(&hw_args.p, &sel, &bounds);
        initial_p[0] = alpha;
        initial_p[1] = gamma;
        hw_args.p[0] = alpha;
        hw_args.p[2] = gamma;
        hw_args.xi.clone_from(&sel);
        hw_args.transform = true;

        let parameters = hw_args.p.clone();
        let mut iteration_objectives = Vec::new();
        let optimum = minimize_lbfgsb(
            |x: &[f64]| sum_of_squared_errors(x, &mut hw_args),
            &initial_p,
            &lb,
            &ub,
            &Options::default(),
            |_: &[f64], objective: f64| iteration_objectives.push(objective),
        )?;

        // The fitted parameters, the smoothing ones back in their own space.
        let mut fitted = vec![f64::NAN; 6 + m];
        fitted[0] = optimum.x[0];
        fitted[2] = optimum.x[1];
        fitted[3] = optimum.x[2];
        fitted[6..].copy_from_slice(&optimum.x[3..]);
        let (alpha, _, gamma) = to_restricted(&fitted, &sel, &bounds);
        Ok(HoltWintersResults {
            y: self.y.clone(),
            m,
            smoothing_level: alpha,
            smoothing_seasonal: gamma,
            initial_level: fitted[3],
            initial_seasons: fitted[6..].to_vec(),
            details: FitDetails {
                start: initial_p,
                parameters,
                optimum,
                iteration_objectives,
            },
        })
    }
}

impl HoltWintersResults {
    /// Returns `forecast(steps)`: the values after the end of the series (`_predict`).
    ///
    /// The smoother runs over the series with the fitted parameters; step `k` of the
    /// forecast is the last level plus the last seasonal value of its position in the cycle.
    ///
    /// The horizon is a Python int: every `i64` gives what the reference gives, without
    /// overflow. statsmodels resolves the last step, `nobs + steps - 1`, as a location of
    /// the data (`get_index_loc`), counted from the end where it is negative.
    ///
    /// The port allocates the arrays numpy allocates in `_predict` of statsmodels 0.15.0
    /// (additive seasonal component, no trend), in the same order and with the same
    /// lengths, and keeps each as long as the reference keeps it: `y_alpha` and `y_gamma`
    /// (`nobs`), the products `alpha * y` and `gamma * y` (`nobs`, dropped after the copy),
    /// the levels `lvls` and the trend `b` (`nobs + steps + 1`), the seasonal values `s`
    /// (`nobs + steps + m + 1`), `phi_h` (`steps + 1` values of `int64`), `_trend` and
    /// `season` (`nobs`), `fitted` (`nobs + steps + 1`), `level`, `err` and `resid`
    /// (`nobs`). The forecast is the tail of `fitted`, a view in the reference, so it takes
    /// no memory of its own.
    ///
    /// Between `season` and `fitted` the reference builds a list of the `steps + 2`
    /// repeated seasonal values as numpy scalars, which numpy then writes into `s` without
    /// an array of its own. The port writes the values directly, but first reserves the
    /// memory of that list, so that it runs out of memory there too: the slots of the
    /// list as CPython 3.13 over-allocates them when it appends (8 bytes each) and 32
    /// bytes per scalar. Measured with 48 zeros, period 24 and 5,000,000 steps under a limit
    /// of the address space (`tests/memory_limit.rs`): both raise numpy's error for
    /// `phi_h` with 152.5 MiB of room after the fit and Python's error without a message
    /// with 153 MiB; the port forecasts from 347.5 MiB on, the reference from about
    /// 348.3 MiB on, and there it varies by about 1 MiB from run to run (pymalloc, which
    /// holds the scalars, takes memory in arenas of 1 MiB).
    ///
    /// # Errors
    ///
    /// - [`KeyError::PredictionEnd`] for `steps <= -2 * nobs`, where the last step lies
    ///   before the data,
    /// - [`ValueError::PredictionEnd`] for other `steps < 1`,
    /// - [`ValueError::MaximumDimension`] where an array would have more than `2**63 - 1`
    ///   values, [`ValueError::ArrayTooBig`] where it would have more than `2**63 - 1`
    ///   bytes,
    /// - [`MemoryError`] for the first of the arrays above whose memory cannot be
    ///   allocated, with numpy's message for that array, and [`Error::OutOfMemory`],
    ///   Python's `MemoryError` without a message, where the memory of the list runs out.
    ///   How much memory there is depends on the machine and on the process.
    pub fn forecast(&self, steps: i64) -> Result<Vec<f64>, Error> {
        let (y, m, nobs) = (&self.y, self.m, self.y.len());
        let observations = i128::try_from(nobs).expect("a length fits 128 bits");
        let end = observations + i128::from(steps) - 1;
        if end < -observations {
            return Err(KeyError::PredictionEnd.into());
        }
        if end < observations {
            return Err(ValueError::PredictionEnd.into());
        }
        let h = usize::try_from(steps).expect("a positive horizon");
        let horizon = i128::from(steps);
        let period = i128::try_from(m).expect("a period");
        let (alpha, gamma) = (self.smoothing_level, self.smoothing_seasonal);

        let mut y_alpha = zeros(observations)?;
        let mut y_gamma = zeros(observations)?;
        let alphac = 1.0 - alpha;
        y_alpha.copy_from_slice(&filled(observations, y.iter().map(|value| alpha * value))?);
        let gammac = 1.0 - gamma;
        y_gamma.copy_from_slice(&filled(observations, y.iter().map(|value| gamma * value))?);
        let mut lvls = zeros(observations + horizon + 1)?;
        let trend = zeros(observations + horizon + 1)?;
        let mut s = zeros(observations + horizon + period + 1)?;
        lvls[0] = self.initial_level;
        s[..m].copy_from_slice(&self.initial_seasons);
        let phi_h = arange(horizon + 1)?;
        for i in 1..=nobs {
            lvls[i] = y_alpha[i - 1] - (alpha * s[i - 1]) + (alphac * lvls[i - 1]);
            s[i + m - 1] = y_gamma[i - 1] - (gamma * lvls[i - 1]) + (gammac * s[i - 1]);
        }
        let trend_copy = filled(observations, trend[1..=nobs].iter().copied())?;
        let season = filled(observations, s[m..nobs + m].iter().copied())?;
        let last_level = lvls[nobs];
        lvls[nobs..].fill(last_level);
        // The seasonal values repeat from the last cycle of the series. The list holds
        // them until numpy has written them; written in place, the values are the same:
        // the places read lie before the first place written.
        let list = python_list(h + 2)?;
        for j in 0..h + 2 {
            s[nobs + m - 1 + j] = s[(nobs - 1) + j % m];
        }
        drop(list);
        // `fitted = trend + s[:-m]`, where the trend is the levels themselves.
        let mut fitted = filled(
            observations + horizon + 1,
            lvls.iter()
                .zip(&s)
                .map(|(level, seasonal)| level + seasonal),
        )?;
        let level = filled(observations, lvls[1..=nobs].iter().copied())?;
        let err = filled(
            observations,
            fitted.iter().zip(y).map(|(value, data)| value - data),
        )?;
        let resid = filled(
            observations,
            y.iter().zip(&fitted).map(|(data, value)| data - value),
        )?;
        drop((y_alpha, y_gamma, lvls, trend, s, phi_h));
        drop((trend_copy, season, level, err, resid));
        fitted.truncate(nobs + h);
        fitted.drain(..nobs);
        Ok(fitted)
    }
}

/// Reserves the memory of a Python list of `count` numpy scalars of `float64`, built by
/// appending one at a time: the slots CPython 3.13 allocates (`list_resize`: `n + n / 8 + 6`
/// rounded down to a multiple of 4 whenever the list is full) and 32 bytes per scalar.
/// Python raises its `MemoryError` without a message when it cannot allocate them.
fn python_list(count: usize) -> Result<Vec<u8>, Error> {
    let mut slots: usize = 0;
    while slots < count {
        let size = slots + 1;
        slots = (size + (size >> 3) + 6) & !3;
    }
    let bytes = slots
        .checked_mul(8)
        .and_then(|slot_bytes| slot_bytes.checked_add(count.checked_mul(32)?))
        .ok_or(Error::OutOfMemory)?;
    let mut memory = Vec::new();
    memory
        .try_reserve_exact(bytes)
        .map_err(|_| Error::OutOfMemory)?;
    Ok(memory)
}

/// Returns `np.zeros((length,))`, or the error numpy raises for that length.
fn zeros(length: i128) -> Result<Vec<f64>, Error> {
    filled(length, std::iter::repeat(0.0))
}

/// Returns `np.arange(1, length + 1)` of `int64`, or the error numpy raises for that length.
fn arange(length: i128) -> Result<Vec<i64>, Error> {
    let (mut values, count) = allocate(length, DataType::Int64)?;
    values.extend((1..).take(count));
    Ok(values)
}

/// Returns an array of `float64` of `length` values taken from `values`, or the error
/// numpy raises for that length.
fn filled(length: i128, values: impl Iterator<Item = f64>) -> Result<Vec<f64>, Error> {
    let (mut array, count) = allocate(length, DataType::Float64)?;
    array.extend(values.take(count));
    Ok(array)
}

/// Returns an empty vector with room for `length` values of 8 bytes and that length, or
/// the error numpy raises when it creates an array of that length: a dimension above
/// `2**63 - 1`, more than `2**63 - 1` bytes, or memory the system does not give.
fn allocate<T>(length: i128, dtype: DataType) -> Result<(Vec<T>, usize), Error> {
    let largest = i128::from(i64::MAX);
    if length > largest {
        return Err(ValueError::MaximumDimension.into());
    }
    if length * 8 > largest {
        return Err(ValueError::ArrayTooBig.into());
    }
    let length = u64::try_from(length).expect("a length that is not negative");
    let count = usize::try_from(length).expect("a length below 2**60");
    let mut values = Vec::new();
    values
        .try_reserve_exact(count)
        .map_err(|_| MemoryError { length, dtype })?;
    Ok((values, count))
}
