//! The search: passes over the devices, pair moves, guard, start plans, events.
//!
//! Port of `search/search.py`. The search starts from a plan and improves it by moves; a
//! move is taken only if the exact objective of the whole plan falls (the guard).
//!
//! The reference reads `time.perf_counter()`; the port reads a [`Clock`], the real one by
//! default ([`PerfCounter`]), a scripted one ([`StepClock`]) for reproducible runs with a
//! time budget. The reference runs the starts in threads; so does the port on the real
//! clock ([`DeviceSearch::solve`]). On a given clock ([`DeviceSearch::solve_with_clock`])
//! it runs them one after the other in their order, which is what the reference gives
//! with a synchronous executor (the result of a start does not depend on the others).

use std::collections::{BTreeSet, HashMap, HashSet};
use std::sync::{Arc, OnceLock};
use std::time::Instant;

use eos_kernel::{Plan, PlanningProblem, SimulationResult, simulate};
use eos_numeric::{NdArray, py};
use eos_objective::objective::{Objective, ObjectiveBreakdown};
use eos_time::pyint::BigInt;

use crate::actions::{
    ROUNDING_EUR, drop_cut_charge, end_waiting, feed_in_first, import_headroom,
    normalize_discharge, pv_limit_possible, release_pv_limit, release_reserve,
};
use crate::appliances;
use crate::broadcast;
use crate::checks::{Violation, check_plan, repair_plan};
use crate::error::{Error, tuple_item};
use crate::moves::MoveContext;
use crate::pysort;
use crate::settings::{SearchSettings, SearchSpace};
use crate::warmstart::{empty_plan, secure_full_charge, thermal_rule_heat, vehicle_rule_plan};

/// The search of the best start converged.
pub const STOP_CONVERGED: &str = "converged";
/// The search of the best start used up its passes.
pub const STOP_MAX_PASSES: &str = "max_passes";
/// The search of the best start ran out of time.
pub const STOP_TIME: &str = "time";

/// The clock of the search: `time.perf_counter()` of the reference \[s\].
pub trait Clock {
    /// Returns the time of the clock \[s\]; only differences and the order count.
    fn perf_counter(&mut self) -> f64;

    /// Whether the search has to end now, as if its time was over. The reference has none:
    /// there a stop ends the task that waits for the search.
    fn stopped(&self) -> bool {
        false
    }

    /// A clock for a start that is searched in its own thread; it reads the same time.
    /// Without one the starts are searched one after the other.
    fn for_thread(&self) -> Option<Box<dyn Clock + Send>> {
        None
    }
}

/// Tells whether a search has to end.
pub type Stop = Arc<dyn Fn() -> bool + Send + Sync>;

/// A clock with an end that comes from outside.
pub struct StoppableClock<C> {
    clock: C,
    stop: Stop,
}

impl<C: Clock> StoppableClock<C> {
    /// Returns `clock` with the end that `stop` tells.
    #[must_use]
    pub fn new(clock: C, stop: Stop) -> Self {
        Self { clock, stop }
    }
}

impl<C: Clock> Clock for StoppableClock<C> {
    fn perf_counter(&mut self) -> f64 {
        self.clock.perf_counter()
    }
    fn stopped(&self) -> bool {
        (self.stop)()
    }
    fn for_thread(&self) -> Option<Box<dyn Clock + Send>> {
        let clock = self.clock.for_thread()?;
        Some(Box::new(StoppableClock::new(clock, self.stop.clone())))
    }
}

impl Clock for Box<dyn Clock + Send> {
    fn perf_counter(&mut self) -> f64 {
        self.as_mut().perf_counter()
    }
    fn stopped(&self) -> bool {
        self.as_ref().stopped()
    }
    fn for_thread(&self) -> Option<Box<dyn Clock + Send>> {
        self.as_ref().for_thread()
    }
}

/// The real clock: seconds since its creation.
#[derive(Debug, Clone, Copy)]
pub struct PerfCounter {
    origin: Instant,
}

impl PerfCounter {
    /// Returns a clock that starts at 0.
    #[must_use]
    pub fn new() -> Self {
        Self {
            origin: Instant::now(),
        }
    }
}

impl Default for PerfCounter {
    fn default() -> Self {
        Self::new()
    }
}

impl Clock for PerfCounter {
    fn perf_counter(&mut self) -> f64 {
        self.origin.elapsed().as_secs_f64()
    }
    fn for_thread(&self) -> Option<Box<dyn Clock + Send>> {
        Some(Box::new(*self))
    }
}

/// A scripted clock: the n-th reading (from 0) is `start + step * n`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct StepClock {
    /// The first reading \[s\].
    pub start: f64,
    /// The time between two readings \[s\].
    pub step: f64,
    /// Readings so far.
    pub calls: u64,
}

impl StepClock {
    /// Returns a clock that reads `start`, then `start + step`, and so on.
    #[must_use]
    pub fn new(start: f64, step: f64) -> Self {
        Self {
            start,
            step,
            calls: 0,
        }
    }
}

impl Clock for StepClock {
    fn perf_counter(&mut self) -> f64 {
        #[allow(clippy::cast_precision_loss, reason = "a count of readings")]
        let value = self.start + self.step * self.calls as f64;
        self.calls += 1;
        value
    }
}

/// The clocks of a search: a clock of the caller, or the real clock.
enum Clocks<'c> {
    Shared(&'c mut dyn Clock),
    Real(PerfCounter),
}

impl Clocks<'_> {
    fn reading(&mut self) -> f64 {
        match self {
            Self::Shared(clock) => clock.perf_counter(),
            Self::Real(clock) => clock.perf_counter(),
        }
    }

    /// Returns the clock a part outside the starts reads.
    fn clock(&mut self) -> &mut dyn Clock {
        match self {
            Self::Shared(clock) => &mut **clock,
            Self::Real(clock) => clock,
        }
    }

    /// A clock for each of `count` threads, if the clock allows several.
    fn for_threads(&self, count: usize) -> Option<Vec<Box<dyn Clock + Send>>> {
        (0..count)
            .map(|_| match self {
                Self::Shared(clock) => clock.for_thread(),
                Self::Real(clock) => clock.for_thread(),
            })
            .collect()
    }
}

/// A start: its settings, plan, order of the devices and the devices of its event.
type Job<'j> = (&'j SearchSettings, Plan, &'j str, &'j [DeviceRef]);

/// A device of the problem: `search.py:DeviceRef`.
#[derive(Debug, Clone, PartialEq, Eq, Hash)]
pub struct DeviceRef {
    /// `"battery"`, `"vehicle"`, `"thermal"` or `"appliance"`; another kind is planned as
    /// a vehicle is, as in the reference.
    pub kind: String,
    /// Index in the respective list of the problem.
    pub index: usize,
}

impl DeviceRef {
    /// Returns the reference to a device.
    #[must_use]
    pub fn new(kind: &str, index: usize) -> Self {
        Self {
            kind: kind.to_owned(),
            index,
        }
    }
}

/// Values by kind in the order the kinds first came: a Python dict of `str` keys.
#[derive(Debug, Clone, PartialEq, Default)]
pub struct Tally<T> {
    /// The pairs in insertion order.
    pub entries: Vec<(String, T)>,
}

impl<T: Copy> Tally<T> {
    /// Returns the value of a kind (`dict.get`).
    #[must_use]
    pub fn get(&self, kind: &str) -> Option<T> {
        self.entries
            .iter()
            .find(|(key, _)| key == kind)
            .map(|&(_, value)| value)
    }

    /// Sets the value of a kind; a new kind goes to the end.
    pub fn set(&mut self, kind: &str, value: T) {
        match self.entries.iter_mut().find(|(key, _)| key == kind) {
            Some(entry) => entry.1 = value,
            None => self.entries.push((kind.to_owned(), value)),
        }
    }
}

/// What a search did: `search.py:SearchStats`, with its defaults.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchStats {
    /// Passes over the devices, summed over the starts.
    pub passes: u64,
    /// Accepted moves by kind.
    pub accepted: Tally<u64>,
    /// Moves the guard refused, by kind.
    pub rejected: Tally<u64>,
    /// Moves that returned the current plan, by kind (`thermal_failed` included).
    pub unchanged: Tally<u64>,
    /// Rejected moves whose partial simulation already looked worse, by kind.
    pub pruned: Tally<u64>,
    /// Sum of the excess of the completely simulated rejected moves \[EUR\], by kind.
    pub excess_eur: Tally<f64>,
    /// Largest such excess, by kind.
    pub excess_max_eur: Tally<f64>,
    /// Slots in which a heat plan was cut back to the electric power limit.
    pub clipped_slots: u64,
    /// Time by phase \[s\].
    pub seconds: Tally<f64>,
    /// Simulations of a whole plan.
    pub full_simulations: u64,
    /// Simulations from the first changed slot on.
    pub partial_simulations: u64,
    /// Why the search of the best start ended: one of the `STOP_*` constants.
    pub stop: String,
    /// Number of starts searched.
    pub starts: u64,
    /// `"warm"` or `"cold"`.
    pub winner: String,
    /// Heat sources with a failed move across all starts (a Python set, in order here).
    pub failed_heat_sources: BTreeSet<usize>,
}

impl Default for SearchStats {
    fn default() -> Self {
        Self {
            passes: 0,
            accepted: Tally::default(),
            rejected: Tally::default(),
            unchanged: Tally::default(),
            pruned: Tally::default(),
            excess_eur: Tally::default(),
            excess_max_eur: Tally::default(),
            clipped_slots: 0,
            seconds: Tally::default(),
            full_simulations: 0,
            partial_simulations: 0,
            stop: STOP_CONVERGED.to_owned(),
            starts: 1,
            winner: "cold".to_owned(),
            failed_heat_sources: BTreeSet::new(),
        }
    }
}

/// The outcome of a search: `search.py:SearchResult`.
#[derive(Debug, Clone)]
pub struct SearchResult {
    /// The best plan found.
    pub plan: Plan,
    /// Its objective with all parts.
    pub objective: ObjectiveBreakdown,
    /// Objective of the start plan of the winning search.
    pub start_objective: ObjectiveBreakdown,
    /// Effort and acceptance statistics.
    pub stats: SearchStats,
    /// Objective after the start and after every accepted move.
    pub trace: Vec<f64>,
    /// Violations of the allowed values in `plan`.
    pub violations: Vec<Violation>,
}

/// Adds one to the count of a kind (`_count`).
fn count(table: &mut Tally<u64>, kind: &str) {
    table.set(kind, table.get(kind).unwrap_or(0) + 1);
}

/// Returns the first slot in which two plans differ, `None` if they are equal.
///
/// Port of `search.py:_first_changed_slot`, with numpy's broadcasting: the width is the
/// largest of the battery, vehicle and heat arrays of two dimensions of `old`; each
/// non-empty array of `old` is compared with that of `new` (`!=`, broadcast), reduced over
/// its first axis (`np.any(axis=0)`) and joined into the flags of the width in place
/// (`|=`). A start slot of an appliance counts where it is not negative; an appliance row
/// that differs only in negative values gives slot 0 if nothing else differs.
///
/// # Errors
///
/// `ValueError("max() iterable argument is empty")` without an array of two dimensions;
/// numpy's `ValueError` for arrays whose shapes do not broadcast, also into the flags of
/// the width, and for comparisons whose iterator or output numpy refuses ("iterator is too
/// large", "array is too big; ..."); numpy's `IndexError` where the starts of `new` broadcast those of `old` to
/// more positions or axes than `old` has.
pub fn first_changed_slot(old: &Plan, new: &Plan) -> Result<Option<usize>, Error> {
    let width = [
        &old.battery_grid_charge,
        &old.vehicle_charge,
        &old.thermal_heat_w,
    ]
    .iter()
    .filter(|array| array.shape().len() == 2)
    .map(|array| array.shape()[1])
    .max()
    .ok_or_else(|| Error::value("max() iterable argument is empty"))?;
    let mut changed = vec![false; width];
    let pairs = [
        (&old.battery_grid_charge, &new.battery_grid_charge),
        (&old.battery_discharge_limit, &new.battery_discharge_limit),
        (&old.battery_pv_charge, &new.battery_pv_charge),
        (&old.battery_export, &new.battery_export),
        (&old.vehicle_charge, &new.vehicle_charge),
        (&old.thermal_heat_w, &new.thermal_heat_w),
    ];
    for (before, after) in pairs {
        if before.is_empty() {
            continue;
        }
        #[allow(clippy::float_cmp, reason = "numpy's != of the plans")]
        let (shape, differs) = broadcast::map(
            (before.shape(), before.as_slice()),
            (after.shape(), after.as_slice()),
            |a, b| a != b,
        )?;
        // np.any(..., axis=0); of a single value the value itself.
        let (reduced, any) = match shape.split_first() {
            None => (Vec::new(), differs),
            Some((&rows, rest)) => {
                let columns: usize = rest.iter().product();
                let any = (0..columns)
                    .map(|column| (0..rows).any(|row| differs[row * columns + column]))
                    .collect();
                (rest.to_vec(), any)
            }
        };
        broadcast::in_place(&[width], &reduced)?;
        for (slot, flag) in changed.iter_mut().enumerate() {
            *flag |= any[broadcast::offset(&[slot], &reduced)];
        }
    }
    let mut first = changed.iter().position(|&flag| flag);
    let (old_starts, new_starts) = (&old.appliance_starts, &new.appliance_starts);
    let (shape, differs) = broadcast::map(
        (old_starts.shape(), old_starts.as_slice()),
        (new_starts.shape(), new_starts.as_slice()),
        |a, b| a != b,
    )?;
    for (position, _) in broadcast::positions(&shape)
        .zip(differs)
        .filter(|&(_, differs)| differs)
    {
        // `old[tuple(row)]`, then `new[tuple(row)]`, as numpy indexes them.
        let a = start_at(old_starts, &position)?;
        let b = start_at(new_starts, &position)?;
        let lowest = [a, b].into_iter().filter(|&start| start >= 0).min();
        if let Some(lowest) = lowest {
            let lowest = usize::try_from(lowest).expect("not negative");
            first = Some(first.map_or(lowest, |first| py::min(first, lowest)));
        } else if first.is_none() {
            first = Some(0);
        }
    }
    Ok(first)
}

/// Returns `starts[tuple(position)]` of numpy: an index per axis of the position.
///
/// # Errors
///
/// numpy's `IndexError` for more indices than axes, or an index beyond its axis.
fn start_at(starts: &NdArray<i64>, position: &[usize]) -> Result<i64, Error> {
    let shape = starts.shape();
    if position.len() > shape.len() {
        return Err(Error::index(format!(
            "too many indices for array: array is {}-dimensional, but {} were indexed",
            shape.len(),
            position.len()
        )));
    }
    let mut flat = 0;
    for (axis, (&index, &length)) in position.iter().zip(shape).enumerate() {
        if index >= length {
            return Err(Error::numpy_index(
                i64::try_from(index).unwrap_or(i64::MAX),
                axis,
                length,
            ));
        }
        flat = flat * length + index;
    }
    Ok(starts.as_slice()[flat])
}

/// Returns `(a0, a1) < (b0, b1)` for Python tuples of a float and an index.
fn tuple_less(a: (f64, usize), b: (f64, usize)) -> bool {
    #[allow(clippy::float_cmp, reason = "Python's == of the first items")]
    if a.0 == b.0 { a.1 < b.1 } else { a.0 < b.0 }
}

/// Returns the batteries by size, largest first (`(-capacity_wh, index)`, sorted with
/// CPython's `list.sort`, which orders NaN capacities as its comparisons leave them).
fn batteries_by_size(problem: &PlanningProblem) -> Vec<usize> {
    let mut keys: Vec<(f64, usize)> = problem
        .batteries
        .iter()
        .enumerate()
        .map(|(index, unit)| (-unit.capacity_wh, index))
        .collect();
    pysort::sort(&mut keys, tuple_less);
    keys.into_iter().map(|(_, index)| index).collect()
}

/// The result of the search of one start: `search.py:_Outcome`.
#[derive(Debug, Clone)]
struct Outcome {
    plan: Plan,
    sim: SimulationResult,
    breakdown: ObjectiveBreakdown,
    start: ObjectiveBreakdown,
    trace: Vec<f64>,
    stats: SearchStats,
}

/// The default settings of a search without settings (`SearchSettings()`).
fn default_settings() -> &'static SearchSettings {
    static DEFAULT: OnceLock<SearchSettings> = OnceLock::new();
    DEFAULT.get_or_init(SearchSettings::default)
}

/// The search of one planning problem: `search.py:DeviceSearch`.
///
/// The reference keeps the state of a search in the instance and searches the first start
/// with it; the port keeps that state in a run per start, so `solve` takes `&self`. The
/// private attributes the reference sets at the end of `solve` (`_plan`, `_trace`, ...)
/// are read by nothing and not kept.
#[derive(Debug)]
pub struct DeviceSearch<'a> {
    problem: &'a PlanningProblem,
    objective: &'a Objective<'a>,
    space: SearchSpace,
    settings: &'a SearchSettings,
}

impl<'a> DeviceSearch<'a> {
    /// Prepares the search; without a space every appliance may start anywhere, without
    /// settings the defaults apply.
    ///
    /// # Errors
    ///
    /// `ValueError("The objective belongs to another problem.")` for an objective of
    /// another problem object, `ValueError("The search space needs one schedule per
    /// appliance.")`, and those of [`SearchSpace::anywhere`] and [`MoveContext::new`].
    pub fn new(
        problem: &'a PlanningProblem,
        objective: &'a Objective<'a>,
        space: Option<&SearchSpace>,
        settings: Option<&'a SearchSettings>,
    ) -> Result<Self, Error> {
        if !std::ptr::eq(objective.problem(), problem) {
            return Err(Error::value("The objective belongs to another problem."));
        }
        let space = match space {
            Some(space) => space.clone(),
            None => SearchSpace::anywhere(problem)?,
        };
        let settings: &'a SearchSettings = match settings {
            Some(settings) => settings,
            None => default_settings(),
        };
        if space.appliances.len() != problem.appliances.len() {
            return Err(Error::value(
                "The search space needs one schedule per appliance.",
            ));
        }
        MoveContext::new(problem, objective, settings)?;
        Ok(Self {
            problem,
            objective,
            space,
            settings,
        })
    }

    /// The search space (the default where none was given).
    #[must_use]
    pub fn space(&self) -> &SearchSpace {
        &self.space
    }

    /// The settings (the defaults where none were given).
    #[must_use]
    pub fn settings(&self) -> &SearchSettings {
        self.settings
    }

    /// Searches for a better plan with the real clock: [`DeviceSearch::solve_with_clock`].
    ///
    /// # Errors
    ///
    /// Those of [`DeviceSearch::solve_with_clock`].
    pub fn solve(
        &self,
        start: Option<&Plan>,
        affected: &[DeviceRef],
    ) -> Result<SearchResult, Error> {
        self.solve_on(start, affected, Clocks::Real(PerfCounter::new()))
    }

    /// Searches for a better plan.
    ///
    /// Port of `search.py:DeviceSearch.solve`, the clock read where the reference reads
    /// `time.perf_counter()` and the starts searched one after the other.
    ///
    /// # Errors
    ///
    /// Those of the parts: [`repair_plan`], the start plans, the moves, the simulation,
    /// the objective and [`check_plan`].
    pub fn solve_with_clock(
        &self,
        start: Option<&Plan>,
        affected: &[DeviceRef],
        clock: &mut dyn Clock,
    ) -> Result<SearchResult, Error> {
        self.solve_on(start, affected, Clocks::Shared(clock))
    }

    /// `solve` on the given clocks.
    fn solve_on(
        &self,
        start: Option<&Plan>,
        affected: &[DeviceRef],
        mut clocks: Clocks<'_>,
    ) -> Result<SearchResult, Error> {
        let problem = self.problem;
        let objective = self.objective;
        let space = Some(&self.space);
        let settings = self.settings;
        let began = clocks.reading();
        let deadline = settings.time_budget_s.map(|budget| began + budget);
        let warm = match start {
            Some(start) => Some(repair_plan(problem, start, space, Some(settings))?),
            None => None,
        };
        let orders = &settings.start_orders;
        let secure = |plan: Plan| -> Result<Plan, Error> {
            Ok(
                secure_full_charge(problem, objective, &plan, space, Some(settings), None, None)?
                    .unwrap_or(plan),
            )
        };
        let mut starts: Vec<(Plan, &str, &[DeviceRef])> = Vec::new();
        let warm = match warm {
            Some(plan) => Some(end_waiting(problem, &plan, settings)?.unwrap_or(plan)),
            None => None,
        };
        let warm = match warm {
            Some(plan) if settings.secure_targets => Some(secure(plan)?),
            other => other,
        };
        if let Some(plan) = &warm {
            starts.push((plan.clone(), tuple_item(orders, 0)?, affected));
        }
        if warm.is_none() || settings.warm_start_compare {
            let cold_affected: &[DeviceRef] = if warm.is_none() { affected } else { &[] };
            let mut plan = empty_plan(problem, space, Some(settings))?;
            if settings.secure_targets {
                plan = secure(plan)?;
            }
            for order in orders {
                starts.push((plan.clone(), order, cold_affected));
            }
            if let Some(waiting) = feed_in_first(problem, &plan, settings)? {
                for order in orders {
                    starts.push((waiting.clone(), order, cold_affected));
                }
            }
            if settings.rule_starts {
                let mut rule =
                    vehicle_rule_plan(problem, objective, space, Some(settings), 0.0, 0)?;
                if settings.secure_targets
                    && let Some(plan) = rule
                {
                    rule = Some(secure(plan)?);
                }
                if let Some(rule) = rule {
                    for order in orders {
                        starts.push((rule.clone(), order, cold_affected));
                    }
                    for number in 0..u64::try_from(settings.random_starts).unwrap_or(0) {
                        let jittered = vehicle_rule_plan(
                            problem,
                            objective,
                            space,
                            Some(settings),
                            settings.random_start_noise,
                            number,
                        )?;
                        if let Some(jittered) = jittered {
                            let order =
                                &orders[usize::try_from(number).expect("small") % orders.len()];
                            starts.push((jittered, order, cold_affected));
                        }
                    }
                }
            }
        }
        let jobs: Vec<Job<'_>> = starts
            .into_iter()
            .map(|(plan, order, start_affected)| (settings, plan, order, start_affected))
            .collect();
        let mut outcomes = self.search_all(jobs, deadline, &mut clocks)?;
        let mut limits_pv = false;
        for battery in 0..problem.batteries.len() {
            if pv_limit_possible(problem, settings, battery)? {
                limits_pv = true;
                break;
            }
        }
        if limits_pv {
            // Released ceilings lower the objective: compare what each plan becomes.
            outcomes = self.finish_all(outcomes, deadline, &mut clocks)?;
        }
        let has_warm = warm.is_some();
        let cold_count = outcomes.len() - usize::from(has_warm);
        let cold_range = usize::from(has_warm)..outcomes.len();
        let pool: Vec<usize> = if cold_count > 0 {
            cold_range.clone().collect()
        } else {
            (0..outcomes.len()).collect()
        };
        let (mut best, mut best_valid) = self.cheapest_valid(&outcomes, &pool)?;
        if cold_count > 0 && settings.refine_factor > 1 {
            let fine = SearchSettings {
                dp_transitions: settings
                    .dp_transitions
                    .saturating_mul(settings.refine_factor),
                refine_factor: 1,
                ..settings.clone()
            }
            .checked()?;
            let base = &outcomes[best].plan;
            let jobs: Vec<Job<'_>> = orders
                .iter()
                .map(|order| (&fine, base.clone(), order.as_str(), &[] as &[DeviceRef]))
                .collect();
            let mut refined = self.search_all(jobs, deadline, &mut clocks)?;
            if limits_pv {
                refined = self.finish_all(refined, deadline, &mut clocks)?;
            }
            let first_refined = outcomes.len();
            outcomes.extend(refined);
            let refined = first_refined..outcomes.len();
            // `cold_outcomes + refined`. Without a warm plan `cold_outcomes` is `outcomes`
            // itself, which `outcomes += refined` has extended: the pool holds the refined
            // outcomes twice, which decides the order of a sort with NaN totals.
            let cold_end = if has_warm {
                first_refined
            } else {
                outcomes.len()
            };
            let pool: Vec<usize> = (cold_range.start..cold_end).chain(refined).collect();
            (best, best_valid) = self.cheapest_valid(&outcomes, &pool)?;
        }
        let mut winner = "cold";
        if has_warm {
            let warm_outcome = &outcomes[0];
            if cold_count == 0 {
                (best, winner) = (0, "warm");
            } else if !self.passes_check(warm_outcome)? {
                eos_log::warning!(
                    "optimization.search.search",
                    "The plan of the warm start fails the check of the allowed values and is \
                     discarded; the plan of the search from scratch is used."
                );
            } else if !best_valid
                || warm_outcome.breakdown.total_eur
                    <= outcomes[best].breakdown.total_eur + settings.warm_start_keep_margin_eur
            {
                (best, winner) = (0, "warm");
            }
        }
        let mut stats = SearchStats {
            stop: outcomes[best].stats.stop.clone(),
            starts: outcomes.len() as u64,
            winner: winner.to_owned(),
            ..SearchStats::default()
        };
        for outcome in &outcomes {
            let part = &outcome.stats;
            stats.passes += part.passes;
            stats
                .failed_heat_sources
                .extend(part.failed_heat_sources.iter().copied());
            stats.clipped_slots += part.clipped_slots;
            stats.full_simulations += part.full_simulations;
            stats.partial_simulations += part.partial_simulations;
            for (target, source) in [
                (&mut stats.accepted, &part.accepted),
                (&mut stats.rejected, &part.rejected),
                (&mut stats.unchanged, &part.unchanged),
                (&mut stats.pruned, &part.pruned),
            ] {
                for (key, value) in &source.entries {
                    target.set(key, target.get(key).unwrap_or(0) + value);
                }
            }
            for (target, source) in [
                (&mut stats.excess_eur, &part.excess_eur),
                (&mut stats.seconds, &part.seconds),
            ] {
                for (key, value) in &source.entries {
                    // `target.get(key, 0) + value`: the int 0 adds as 0.0.
                    target.set(key, target.get(key).unwrap_or(0.0) + value);
                }
            }
            for (key, value) in &part.excess_max_eur.entries {
                let held = stats.excess_max_eur.get(key).unwrap_or(0.0);
                stats.excess_max_eur.set(key, py::max(held, *value));
            }
        }
        let mut best = outcomes.swap_remove(best);
        if !limits_pv {
            best = self.finished(best, deadline, clocks.clock())?;
        }
        let total = clocks.reading() - began;
        stats.seconds.set("total", total);
        let violations = check_plan(problem, &best.plan, space, Some(settings))?;
        Ok(SearchResult {
            plan: best.plan,
            objective: best.breakdown,
            start_objective: best.start,
            stats,
            trace: best.trace,
            violations,
        })
    }

    /// Returns the outcomes with their plans as they are emitted, in their order.
    fn finish_all(
        &self,
        outcomes: Vec<Outcome>,
        deadline: Option<f64>,
        clocks: &mut Clocks<'_>,
    ) -> Result<Vec<Outcome>, Error> {
        outcomes
            .into_iter()
            .map(|outcome| self.finished(outcome, deadline, clocks.clock()))
            .collect()
    }

    /// Returns an outcome with the plan as it is emitted (`_finished`).
    ///
    /// The plan gets the largest equivalent discharge ceilings. The batteries cover
    /// unplanned consumption from a reserve they are only held at, and charge unplanned PV
    /// where the plan does not feed it in. With PV charge limits newly stored PV can lower
    /// the objective, so the candidates are finished before they are compared.
    fn finished(
        &self,
        outcome: Outcome,
        deadline: Option<f64>,
        clock: &mut dyn Clock,
    ) -> Result<Outcome, Error> {
        let (problem, settings) = (self.problem, self.settings);
        let normalized = normalize_discharge(problem, &outcome.plan, settings, Some(&outcome.sim))?;
        let after_normalize = normalized.as_ref().unwrap_or(&outcome.plan);
        let dropped = drop_cut_charge(problem, after_normalize)?;
        let after_drop = dropped
            .as_ref()
            .or(normalized.as_ref())
            .unwrap_or(&outcome.plan);
        let released = release_reserve(problem, after_drop, settings, None)?;
        let kept = released.as_ref().unwrap_or(after_drop);
        let lifted = release_pv_limit(problem, self.objective, kept, settings, deadline, clock)?;
        let stored = lifted.is_some();
        let Some(plan) = lifted.or(released).or(dropped).or(normalized) else {
            return Ok(outcome);
        };
        let sim = simulate(problem, &plan, 0, None, None, None)?;
        let breakdown = self.objective.evaluate(&plan, &sim, None)?;
        let mut trace = outcome.trace;
        // Newly curtailed PV is stored. A trace has the total of its start.
        if stored
            && trace
                .last()
                .is_some_and(|&last| breakdown.total_eur < last - ROUNDING_EUR)
        {
            trace.push(breakdown.total_eur);
        }
        Ok(Outcome {
            plan,
            sim,
            breakdown,
            start: outcome.start,
            trace,
            stats: outcome.stats,
        })
    }

    /// Searches every start: in threads where the clock allows it (each with a clock of its
    /// own that reads the same time), else one after the other, as the reference does.
    /// Every start runs to its end, also after another failed; the outcomes are in the order
    /// of the starts, and the first error in that order counts.
    fn search_all(
        &self,
        jobs: Vec<Job<'_>>,
        deadline: Option<f64>,
        clocks: &mut Clocks<'_>,
    ) -> Result<Vec<Outcome>, Error> {
        let threads = (jobs.len() > 1)
            .then(|| clocks.for_threads(jobs.len()))
            .flatten();
        match threads {
            Some(threads) => {
                let results: Vec<Result<Outcome, Error>> = std::thread::scope(|scope| {
                    let handles: Vec<_> = jobs
                        .into_iter()
                        .zip(threads)
                        .map(|((settings, plan, order, affected), mut clock)| {
                            scope.spawn(move || {
                                self.search_from(
                                    settings, plan, order, affected, deadline, &mut clock,
                                )
                            })
                        })
                        .collect();
                    handles
                        .into_iter()
                        .map(|handle| match handle.join() {
                            Ok(result) => result,
                            Err(panic) => std::panic::resume_unwind(panic),
                        })
                        .collect()
                });
                results.into_iter().collect()
            }
            None => {
                // Every start runs, also after one failed: the executor of the reference runs
                // every submitted start, and `future.result()` raises the first error in the
                // order of the starts once all were submitted (the synchronous executor of
                // the recorder runs each at its submission, so all read the clock first).
                let results: Vec<Result<Outcome, Error>> = jobs
                    .into_iter()
                    .map(|(settings, plan, order, affected)| {
                        let clock: &mut dyn Clock = match clocks {
                            Clocks::Shared(clock) => &mut **clock,
                            Clocks::Real(real) => real,
                        };
                        self.search_from(settings, plan, order, affected, deadline, clock)
                    })
                    .collect();
                results.into_iter().collect()
            }
        }
    }

    /// Returns whether the plan of an outcome has no violation (`_passes_check`).
    fn passes_check(&self, outcome: &Outcome) -> Result<bool, Error> {
        Ok(check_plan(
            self.problem,
            &outcome.plan,
            Some(&self.space),
            Some(self.settings),
        )?
        .is_empty())
    }

    /// Returns the cheapest of the outcomes at `pool` that passes the check, and whether
    /// one does; else the cheapest (`_cheapest_valid`, `sorted` by the total).
    fn cheapest_valid(&self, outcomes: &[Outcome], pool: &[usize]) -> Result<(usize, bool), Error> {
        let totals: Vec<f64> = pool
            .iter()
            .map(|&index| outcomes[index].breakdown.total_eur)
            .collect();
        let (position, valid) = cheapest(&totals, |position| {
            self.passes_check(&outcomes[pool[position]])
        })?;
        Ok((pool[position], valid))
    }

    /// Searches from `plan` with one order of the devices (`_search_from`).
    fn search_from(
        &self,
        settings: &SearchSettings,
        plan: Plan,
        order: &str,
        affected: &[DeviceRef],
        deadline: Option<f64>,
        clock: &mut dyn Clock,
    ) -> Result<Outcome, Error> {
        let mut stats = SearchStats::default();
        let sim = simulate(self.problem, &plan, 0, None, None, None)?;
        stats.full_simulations += 1;
        let breakdown = self.objective.evaluate(&plan, &sim, None)?;
        let start = breakdown;
        let mut run = Run {
            problem: self.problem,
            objective: self.objective,
            space: &self.space,
            settings,
            moves: MoveContext::new(self.problem, self.objective, settings)?,
            clock,
            deadline,
            batteries_first: order == "batteries_first",
            version: 1,
            tried: HashMap::new(),
            trace: vec![breakdown.total_eur],
            stats,
            plan,
            sim,
            breakdown,
        };
        run.run(affected)?;
        if !self.problem.thermal.is_empty() && run.out_of_time() {
            run.finish_timed_out_heat()?;
        }
        Ok(Outcome {
            plan: run.plan,
            sim: run.sim,
            breakdown: run.breakdown,
            start,
            trace: run.trace,
            stats: run.stats,
        })
    }
}

/// The state of the search of one start: the private attributes of a `DeviceSearch`.
struct Run<'r, 'a> {
    problem: &'a PlanningProblem,
    objective: &'a Objective<'a>,
    space: &'r SearchSpace,
    settings: &'r SearchSettings,
    moves: MoveContext<'r>,
    clock: &'r mut dyn Clock,
    deadline: Option<f64>,
    batteries_first: bool,
    version: u64,
    tried: HashMap<(String, usize, Option<usize>), u64>,
    trace: Vec<f64>,
    stats: SearchStats,
    plan: Plan,
    sim: SimulationResult,
    breakdown: ObjectiveBreakdown,
}

/// A device or pair key of `_tried`: `(kind, index, -1)` or `(kind, storage, storage)`,
/// `None` for the `-1` of a device.
fn key(kind: &str, a: usize, b: Option<usize>) -> (String, usize, Option<usize>) {
    (kind.to_owned(), a, b)
}

impl Run<'_, '_> {
    fn now(&mut self) -> f64 {
        self.clock.perf_counter()
    }

    /// The event phase, then passes until nothing improves (`_run`).
    fn run(&mut self, affected: &[DeviceRef]) -> Result<(), Error> {
        if !affected.is_empty() {
            let event_clock = self.now();
            self.event_phase(affected)?;
            let spent = self.now() - event_clock;
            self.add_time("event", spent);
        }
        self.stats.stop = STOP_MAX_PASSES.to_owned();
        for _ in 0..self.settings.max_passes.max(0) {
            if self.out_of_time() {
                self.stats.stop = STOP_TIME.to_owned();
                break;
            }
            self.stats.passes += 1;
            let mut changed = self.single_pass()?;
            if !changed {
                changed = self.pair_pass(None)?;
            }
            if !changed {
                self.stats.stop = if self.out_of_time() {
                    STOP_TIME
                } else {
                    STOP_CONVERGED
                }
                .to_owned();
                break;
            }
        }
        Ok(())
    }

    fn add_time(&mut self, phase: &str, seconds: f64) {
        let held = self.stats.seconds.get(phase).unwrap_or(0.0);
        self.stats.seconds.set(phase, held + seconds);
    }

    fn out_of_time(&mut self) -> bool {
        if self.clock.stopped() {
            return true;
        }
        match self.deadline {
            Some(deadline) => self.now() >= deadline,
            None => false,
        }
    }

    /// Makes `plan` the current plan (`_adopt`).
    fn adopt(&mut self, plan: Plan) -> Result<(), Error> {
        self.sim = simulate(self.problem, &plan, 0, None, None, None)?;
        self.stats.full_simulations += 1;
        self.breakdown = self.objective.evaluate(&plan, &self.sim, None)?;
        self.plan = plan;
        self.version += 1;
        self.trace.push(self.breakdown.total_eur);
        Ok(())
    }

    /// The objective of `plan` from `slot` on, from the current state (`_partial_total`).
    fn partial_total(&mut self, plan: &Plan, slot: usize) -> Result<f64, Error> {
        let thermal = match &self.sim.thermal {
            Some(thermal) => Some(thermal.state_at(slot)?),
            None => None,
        };
        let column = |array: &NdArray<f64>, slot: usize| -> Vec<f64> {
            let width = array.shape()[1];
            array
                .as_slice()
                .chunks(width)
                .map(|row| row[slot])
                .collect()
        };
        let soc = column(&self.sim.soc_wh, slot);
        let result = simulate(self.problem, plan, slot, Some(&soc), thermal.as_ref(), None)?;
        self.stats.partial_simulations += 1;
        let pct = &self.sim.soc_pct;
        let (rows, width) = (pct.shape()[0], pct.shape()[1]);
        let take = slot.min(width);
        let earlier: Vec<f64> = pct
            .as_slice()
            .chunks(width.max(1))
            .take(rows)
            .flat_map(|row| row[..take].iter().copied())
            .collect();
        let earlier = NdArray::from_vec(&[rows, take], earlier).expect("the shape of the data");
        Ok(self
            .objective
            .evaluate(plan, &result, Some(&earlier))?
            .total_eur)
    }

    /// The guard: takes the candidate if the exact objective falls (`_consider`).
    fn consider(
        &mut self,
        candidate: Plan,
        kind: &str,
        preserve_grid_limit: bool,
    ) -> Result<bool, Error> {
        let clock = self.now();
        let eps = self.settings.min_improvement_eur;
        let first = first_changed_slot(&self.plan, &candidate)?;
        let mut accepted = false;
        match first {
            None => count(&mut self.stats.unchanged, kind),
            Some(first) => {
                let mut promising = true;
                if first > 0 {
                    let plan = self.plan.clone();
                    promising = self.partial_total(&candidate, first)?
                        < self.partial_total(&plan, first)? - eps;
                }
                if promising {
                    let result = simulate(self.problem, &candidate, 0, None, None, None)?;
                    self.stats.full_simulations += 1;
                    let grows = preserve_grid_limit
                        && result
                            .import_excess_wh
                            .iter()
                            .zip(&self.sim.import_excess_wh)
                            .any(|(&excess, &held)| excess > held + 1e-6);
                    if !grows {
                        let breakdown = self.objective.evaluate(&candidate, &result, None)?;
                        if breakdown.total_eur < self.breakdown.total_eur - eps {
                            self.trace.push(breakdown.total_eur);
                            self.plan = candidate;
                            self.sim = result;
                            self.breakdown = breakdown;
                            self.version += 1;
                            accepted = true;
                        } else {
                            let excess = breakdown.total_eur - self.breakdown.total_eur;
                            let sum = self.stats.excess_eur.get(kind).unwrap_or(0.0) + excess;
                            self.stats.excess_eur.set(kind, sum);
                            let held = self.stats.excess_max_eur.get(kind).unwrap_or(excess);
                            self.stats.excess_max_eur.set(kind, py::max(held, excess));
                        }
                    }
                } else {
                    count(&mut self.stats.pruned, kind);
                }
                let table = if accepted {
                    &mut self.stats.accepted
                } else {
                    &mut self.stats.rejected
                };
                count(table, kind);
            }
        }
        let spent = self.now() - clock;
        self.add_time("guard", spent);
        Ok(accepted)
    }

    /// The storage index of a battery or vehicle (`_storage_of`).
    fn storage_of(&self, device: &DeviceRef) -> usize {
        if device.kind == "battery" {
            device.index
        } else {
            // A Python int; beyond the usize range every lookup with it fails the same
            // way ("cannot fit 'int' into an index-sized integer").
            self.problem.batteries.len().saturating_add(device.index)
        }
    }

    /// Re-plans one device; returns whether the plan changed (`_device_move`).
    fn device_move(&mut self, device: &DeviceRef) -> Result<bool, Error> {
        let tried = key(&device.kind, device.index, None);
        if self.tried.get(&tried) == Some(&self.version) {
            return Ok(false);
        }
        let clock = self.now();
        let before = self.version;
        if device.kind == "appliance" {
            self.appliance_move(device.index)?;
        } else if device.kind == "thermal" {
            let deadline = self.deadline;
            let remaining = deadline.map(|deadline| py::max(deadline - self.now(), 0.0));
            self.moves.clipped_slots = 0;
            let candidate =
                self.moves
                    .plan_thermal(&self.plan, &self.sim, device.index, remaining)?;
            self.stats.clipped_slots += self.moves.clipped_slots as u64;
            let spent = self.now() - clock;
            self.add_time("thermal", spent);
            if let Some(candidate) = candidate {
                // A rejected heat plan leaves the plan held.
                self.consider(candidate, "thermal", false)?;
            } else if tuple_item(&self.problem.thermal, device.index)?
                .heat_limit_w()
                .iter()
                .any(|&limit| limit != 0.0)
            {
                count(&mut self.stats.unchanged, "thermal_failed");
                self.stats.failed_heat_sources.insert(device.index);
            }
        } else {
            let storage = self.storage_of(device);
            let candidate = self.moves.plan_single(&self.plan, &self.sim, storage)?;
            let spent = self.now() - clock;
            self.add_time(&device.kind, spent);
            if let Some(candidate) = candidate {
                self.consider(candidate, &device.kind, false)?;
            }
            if device.kind == "vehicle"
                && self.settings.vehicle_frozen_view
                && !self.problem.batteries.is_empty()
            {
                self.vehicle_frozen_move(device)?;
            }
        }
        if device.kind == "appliance" {
            let spent = self.now() - clock;
            self.add_time("appliance", spent);
        }
        let changed = self.version != before;
        if !changed {
            self.tried.insert(tried, self.version);
        }
        Ok(changed)
    }

    /// Re-plans a vehicle as if the batteries did not discharge (`_vehicle_frozen_move`).
    fn vehicle_frozen_move(&mut self, device: &DeviceRef) -> Result<(), Error> {
        let clock = self.now();
        let mut frozen = self.plan.copy();
        frozen.battery_discharge_limit.as_mut_slice().fill(0.0);
        let frozen_sim = simulate(self.problem, &frozen, 0, None, None, None)?;
        self.stats.full_simulations += 1;
        let storage = self.storage_of(device);
        let candidate = self.moves.plan_single(&frozen, &frozen_sim, storage)?;
        let spent = self.now() - clock;
        self.add_time("vehicle", spent);
        let Some(candidate) = candidate else {
            return Ok(());
        };
        let mut merged = self.plan.copy();
        let width = merged.vehicle_charge.shape()[1];
        let row = device.index * width..(device.index + 1) * width;
        if row.end > merged.vehicle_charge.len() {
            return Err(Error::numpy_position(
                device.index,
                0,
                merged.vehicle_charge.shape()[0],
            ));
        }
        merged.vehicle_charge.as_mut_slice()[row.clone()]
            .copy_from_slice(&candidate.vehicle_charge.as_slice()[row]);
        self.consider(merged, "vehicle_frozen", false)?;
        Ok(())
    }

    /// The first `cycles` start slots of an appliance in the current plan.
    fn current_starts(&self, index: usize, cycles: usize) -> Vec<i64> {
        let width = self.plan.appliance_starts.shape()[1];
        let row = &self.plan.appliance_starts.as_slice()[index * width..(index + 1) * width];
        row[..cycles.min(width)].to_vec()
    }

    /// Re-plans the start slots of an appliance (`_appliance_move`).
    fn appliance_move(&mut self, index: usize) -> Result<(), Error> {
        let schedule = tuple_item(&self.space.appliances, index)?.clone();
        let cycles = *tuple_item(&self.problem.appliance_cycles, index)?;
        let joint = appliances::joint_size(&schedule, cycles)?;
        if joint <= BigInt::from(self.settings.appliance_joint_limit) {
            let rows = appliances::joint_rows(&schedule, cycles)?;
            self.try_rows(index, &rows)?;
            return Ok(());
        }
        for _ in 0..2 {
            let mut moved = false;
            for cycle in 0..cycles {
                let current = self.current_starts(index, cycles);
                let rows = appliances::cycle_rows(&schedule, &current, cycle)?;
                moved |= self.try_rows(index, &rows)?;
            }
            if !moved {
                break;
            }
        }
        Ok(())
    }

    /// Evaluates start rows of an appliance as a batch and takes the best one if it is
    /// better (`_try_rows`).
    fn try_rows(&mut self, index: usize, rows: &[Vec<i64>]) -> Result<bool, Error> {
        if rows.is_empty() {
            return Ok(false);
        }
        let cycles = *tuple_item(&self.problem.appliance_cycles, index)?;
        let width = self.plan.appliance_starts.shape()[1];
        let mut plans = Vec::with_capacity(rows.len() + 1);
        plans.push(self.plan.clone());
        for row in rows {
            let mut candidate = self.plan.clone();
            // `candidate.appliance_starts[index, :cycles] = row`
            let take = cycles.min(width);
            let (_, starts) = broadcast::item_mut(&mut candidate.appliance_starts, index)?;
            broadcast::assign((&[take], &mut starts[..take]), (&[row.len()], row))?;
            plans.push(candidate);
        }
        let guard_clock = self.now();
        let totals = self.objective.evaluate_batch(&plans)?.total_eur;
        self.stats.full_simulations += plans.len() as u64;
        let best = argmin(&totals[1..]) + 1;
        let accepted = totals[best] < totals[0] - self.settings.min_improvement_eur;
        if accepted {
            let plan = plans.swap_remove(best);
            self.adopt(plan)?;
        }
        let table = if accepted {
            &mut self.stats.accepted
        } else {
            &mut self.stats.rejected
        };
        count(table, "appliance");
        let spent = self.now() - guard_clock;
        self.add_time("guard", spent);
        Ok(accepted)
    }

    /// Re-plans two storages together while it pays (`_pair_move`).
    fn pair_move(
        &mut self,
        kind: &str,
        first: &DeviceRef,
        second: &DeviceRef,
    ) -> Result<bool, Error> {
        let (a, b) = (self.storage_of(first), self.storage_of(second));
        let tried = key(kind, a, Some(b));
        if self.tried.get(&tried) == Some(&self.version) {
            return Ok(false);
        }
        let mut changed = false;
        for _ in 0..3 {
            if self.out_of_time() {
                break;
            }
            let clock = self.now();
            let candidate = self.moves.plan_pair(&self.plan, &self.sim, a, b)?;
            let spent = self.now() - clock;
            self.add_time("pair", spent);
            let Some(candidate) = candidate else {
                break;
            };
            if !self.consider(candidate, &format!("pair_{kind}"), false)? {
                break;
            }
            changed = true;
        }
        if !changed {
            self.tried.insert(tried, self.version);
        }
        Ok(changed)
    }

    fn order(&self) -> Result<Vec<DeviceRef>, Error> {
        device_order(self.problem, self.settings, self.batteries_first)
    }

    fn single_pass(&mut self) -> Result<bool, Error> {
        let mut changed = false;
        for device in self.order()? {
            if self.out_of_time() {
                break;
            }
            changed |= self.device_move(&device)?;
        }
        Ok(changed)
    }

    fn pair_pass(&mut self, only: Option<&HashSet<DeviceRef>>) -> Result<bool, Error> {
        let mut changed = false;
        for (kind, first, second) in pair_moves(self.problem, &self.settings.pair_moves) {
            if let Some(only) = only
                && !only.contains(&first)
                && !only.contains(&second)
            {
                continue;
            }
            if self.out_of_time() {
                break;
            }
            changed |= self.pair_move(&kind, &first, &second)?;
        }
        Ok(changed)
    }

    /// Re-plans the devices of an event first, then their pair moves (`_event_phase`).
    fn event_phase(&mut self, affected: &[DeviceRef]) -> Result<(), Error> {
        for device in affected {
            if self.out_of_time() {
                return Ok(());
            }
            self.device_move(device)?;
        }
        let only: HashSet<DeviceRef> = affected.iter().cloned().collect();
        self.pair_pass(Some(&only))?;
        Ok(())
    }

    /// Offers a bounded heat seed for every source still off when the search ran out of
    /// time (`_finish_timed_out_heat`).
    fn finish_timed_out_heat(&mut self) -> Result<(), Error> {
        let problem = self.problem;
        let limited_import = problem.grid.import_limit_w.is_some();
        let slots = problem.slots();
        for (device, unit) in problem.thermal.iter().enumerate() {
            let Some(thermal) = &self.sim.thermal else {
                continue;
            };
            let heat_width = self.plan.thermal_heat_w.shape()[1];
            let heat_row = &self.plan.thermal_heat_w.as_slice()
                [device * heat_width..(device + 1) * heat_width];
            if heat_row.iter().any(|&heat| heat != 0.0) {
                continue;
            }
            let mut available_wh = vec![f64::INFINITY; slots];
            if limited_import {
                let headroom = import_headroom(problem, &self.sim, false)?;
                available_wh = headroom
                    .as_slice()
                    .iter()
                    .zip(&self.sim.grid_export_wh)
                    .zip(&self.sim.export_curtailed_wh)
                    .map(|((&room, &export), &curtailed)| {
                        eos_numeric::np::maximum(room, 0.0) + export + curtailed
                    })
                    .collect();
            }
            let temperatures = &thermal.temperature_c()[device];
            let states = temperatures.shape()[1];
            let room: Vec<f64> = temperatures
                .as_slice()
                .chunks(states)
                .skip(1)
                .map(|row| row[0])
                .collect();
            let electric = thermal.electric_wh();
            let electric_width = electric.shape()[1];
            let budget: Vec<f64> = electric.as_slice()
                [device * electric_width..(device + 1) * electric_width]
                .iter()
                .zip(&available_wh)
                .map(|(&used, &free)| used + free)
                .collect();
            let heat = thermal_rule_heat(unit, &room, &budget)?;
            if heat.iter().any(|&value| value != 0.0) {
                let mut candidate = self.plan.copy();
                candidate.thermal_heat_w.as_mut_slice()
                    [device * heat_width..(device + 1) * heat_width]
                    .copy_from_slice(&heat);
                self.consider(candidate, "thermal", limited_import)?;
            }
        }
        Ok(())
    }
}

/// Returns the position of the cheapest total whose candidate passes the check, and
/// whether one does; else the cheapest (`DeviceSearch._cheapest_valid`).
///
/// The totals are sorted as Python's `sorted` sorts them ([`pysort::sort`], also with NaN);
/// `passes` is asked in that order until one passes.
///
/// # Errors
///
/// Those of `passes`.
///
/// # Panics
///
/// Without totals (the reference has a candidate for every start).
pub fn cheapest(
    totals: &[f64],
    mut passes: impl FnMut(usize) -> Result<bool, Error>,
) -> Result<(usize, bool), Error> {
    let mut ordered: Vec<usize> = (0..totals.len()).collect();
    pysort::sort(&mut ordered, |a, b| totals[a] < totals[b]);
    for &position in &ordered {
        if passes(position)? {
            return Ok((position, true));
        }
    }
    Ok((ordered[0], false))
}

/// Returns the devices in the order of a start; appliances always come last.
///
/// Port of `search.py:DeviceSearch._order`: batteries by size (largest first, then by
/// index), vehicles by departure (the last slot they are plugged in, -1 for none, then by
/// index); `batteries_first` (the order `"batteries_first"`; any other name puts the
/// vehicles first) and the thermal devices first, last, both (`"firstlast"`) or not at all.
///
/// # Errors
///
/// Those of [`PlanningProblem::kernel_arrays`].
pub fn device_order(
    problem: &PlanningProblem,
    settings: &SearchSettings,
    batteries_first: bool,
) -> Result<Vec<DeviceRef>, Error> {
    let batteries = problem.batteries.len();
    let available = &problem.kernel_arrays()?.storage_available;
    let width = available.shape()[1];
    let departure = |vehicle: usize| -> i64 {
        let row =
            &available.as_slice()[(batteries + vehicle) * width..(batteries + vehicle + 1) * width];
        row.iter()
            .rposition(|&value| value > 0.0)
            .map_or(-1, |slot| i64::try_from(slot).expect("a slot"))
    };
    let mut vehicles: Vec<(i64, usize)> = (0..problem.vehicles.len())
        .map(|vehicle| (departure(vehicle), vehicle))
        .collect();
    vehicles.sort_unstable();
    let vehicles: Vec<DeviceRef> = vehicles
        .into_iter()
        .map(|(_, vehicle)| DeviceRef::new("vehicle", vehicle))
        .collect();
    let sizes: Vec<DeviceRef> = batteries_by_size(problem)
        .into_iter()
        .map(|battery| DeviceRef::new("battery", battery))
        .collect();
    let (first, second) = if batteries_first {
        (sizes, vehicles)
    } else {
        (vehicles, sizes)
    };
    let heat: Vec<DeviceRef> = (0..problem.thermal.len())
        .map(|device| DeviceRef::new("thermal", device))
        .collect();
    let position = settings.thermal_order.as_str();
    let mut order = Vec::new();
    if matches!(position, "first" | "firstlast") {
        order.extend(heat.iter().cloned());
    }
    order.extend(first);
    order.extend(second);
    if matches!(position, "last" | "firstlast") {
        order.extend(heat);
    }
    order.extend(
        (0..problem.appliances.len()).map(|appliance| DeviceRef::new("appliance", appliance)),
    );
    Ok(order)
}

/// Returns the pair moves of the given kinds: `(kind, first, second)`.
///
/// Port of `search.py:DeviceSearch._pairs`: `ee` every two vehicles, `eb` every vehicle
/// with every battery, `bb` every two batteries (by size, as in [`device_order`]), in this
/// order of the kinds whatever their order in `kinds`.
#[must_use]
pub fn pair_moves(
    problem: &PlanningProblem,
    kinds: &[String],
) -> Vec<(String, DeviceRef, DeviceRef)> {
    let has = |kind: &str| kinds.iter().any(|name| name == kind);
    let vehicles: Vec<DeviceRef> = (0..problem.vehicles.len())
        .map(|vehicle| DeviceRef::new("vehicle", vehicle))
        .collect();
    let batteries: Vec<DeviceRef> = batteries_by_size(problem)
        .into_iter()
        .map(|battery| DeviceRef::new("battery", battery))
        .collect();
    let mut pairs = Vec::new();
    let combinations = |devices: &[DeviceRef], kind: &str, pairs: &mut Vec<_>| {
        for (position, a) in devices.iter().enumerate() {
            for b in &devices[position + 1..] {
                pairs.push((kind.to_owned(), a.clone(), b.clone()));
            }
        }
    };
    if has("ee") {
        combinations(&vehicles, "ee", &mut pairs);
    }
    if has("eb") {
        for vehicle in &vehicles {
            for battery in &batteries {
                pairs.push(("eb".to_owned(), vehicle.clone(), battery.clone()));
            }
        }
    }
    if has("bb") {
        combinations(&batteries, "bb", &mut pairs);
    }
    pairs
}

/// `np.argmin` of floats: the first NaN, else the first minimum.
fn argmin(values: &[f64]) -> usize {
    if let Some(position) = values.iter().position(|value| value.is_nan()) {
        return position;
    }
    let mut best = 0;
    for (position, &value) in values.iter().enumerate() {
        if value < values[best] {
            best = position;
        }
    }
    best
}
