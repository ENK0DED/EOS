//! Inputs of the device by device search that are not part of the planning problem.
//!
//! Port of `akkudoktoreos/optimization/search/settings.py`.
//!
//! [`SearchSettings`] holds the decided control levels and the effort limits;
//! [`ApplianceSchedule`] holds, per household appliance, the start slots a cycle may use
//! (computed from windows and deadlines by the caller).

use eos_kernel::PlanningProblem;
use eos_numeric::py;
use eos_pvlib::pystr;

use crate::error::{Error, tuple_item};
use crate::pysort;

/// Control levels and effort limits of the search.
///
/// Port of the frozen dataclass `settings.py:SearchSettings`. [`SearchSettings::default`]
/// has its defaults; [`SearchSettings::checked`] is its `__post_init__`. The ints of the
/// reference are Python ints; here they are `i64`. The one product of two of them, the
/// transitions of the refining search (`dp_transitions * refine_factor`), saturates at
/// `i64::MAX`, where Python goes on with a larger int.
#[derive(Debug, Clone, PartialEq)]
pub struct SearchSettings {
    /// Discharge ceilings a battery may use, as factor of its rated discharge power.
    pub discharge_levels: Vec<f64>,
    /// Battery export levels (direct marketing only).
    pub export_levels: Vec<f64>,
    /// A battery may be told not to charge from PV.
    pub pv_charge_switchable: bool,
    /// Discharge ceilings per battery; a missing entry takes `discharge_levels` (an empty
    /// entry is no levels).
    pub battery_discharge_levels: Vec<Vec<f64>>,
    /// Export levels per battery; a missing entry takes `export_levels`.
    pub battery_export_levels: Vec<Vec<f64>>,
    /// PV charging switchable per battery; a missing entry takes `pv_charge_switchable`.
    pub battery_pv_switchable: Vec<bool>,
    /// Least number of nodes of the state of charge grid of the single device planning.
    pub soc_nodes: i64,
    /// Most nodes.
    pub soc_nodes_max: i64,
    /// Effort of one single device planning (slot simulations that decide the nodes).
    pub dp_transitions: i64,
    /// Number of levels per control that the pair moves choose from.
    pub pair_levels: i64,
    /// Cells of the state grid of a pair move per storage.
    pub pair_cells: i64,
    /// Half width of the corridor around the current trajectory in cells.
    pub pair_corridor: i64,
    /// Kinds of pair moves: `"ee"`, `"eb"`, `"bb"`.
    pub pair_moves: Vec<String>,
    /// Where the thermal devices stand in a pass: `"first"`, `"last"` or `"firstlast"`.
    pub thermal_order: String,
    /// Orders of the devices that a search from scratch starts with.
    pub start_orders: Vec<String>,
    /// From scratch, also start from the vehicle rule plan.
    pub rule_starts: bool,
    /// A vehicle is also planned against batteries that do not discharge.
    pub vehicle_frozen_view: bool,
    /// A search from a given plan also runs the full search from scratch.
    pub warm_start_compare: bool,
    /// The plan from the given plan is kept unless the search from scratch is cheaper by
    /// more than this \[EUR\].
    pub warm_start_keep_margin_eur: f64,
    /// The start plans from scratch first reach every full charge target that can be
    /// reached.
    pub secure_targets: bool,
    /// After the starts the best plan is searched again with this many times the effort.
    pub refine_factor: i64,
    /// Further starts from the vehicle rule plan with noisy slot prices.
    pub random_starts: i64,
    /// Relative standard deviation of that noise.
    pub random_start_noise: f64,
    /// Maximum number of passes over the devices.
    pub max_passes: i64,
    /// Stop starting new moves after this time \[s\]; `None` for no limit.
    pub time_budget_s: Option<f64>,
    /// A move is accepted only if the objective falls by more than this \[EUR\].
    pub min_improvement_eur: f64,
    /// Cycles of one appliance are searched jointly while the number of combinations is
    /// at most this.
    pub appliance_joint_limit: i64,
    /// Per battery whether a plan may limit its PV charge power; a missing entry means no.
    /// Only used with a grid export limit.
    pub battery_pv_limitable: Vec<bool>,
}

impl Default for SearchSettings {
    /// The defaults of the dataclass. `discharge_levels` is
    /// `tuple(round(j / 10.0, 10) for j in range(1, 11))`.
    fn default() -> Self {
        Self {
            discharge_levels: (1..11_i32)
                .map(|j| py::round_digits(f64::from(j) / 10.0, 10))
                .collect(),
            export_levels: vec![0.5, 1.0],
            pv_charge_switchable: true,
            battery_discharge_levels: Vec::new(),
            battery_export_levels: Vec::new(),
            battery_pv_switchable: Vec::new(),
            soc_nodes: 15,
            soc_nodes_max: 301,
            dp_transitions: 30_000,
            pair_levels: 2,
            pair_cells: 20,
            pair_corridor: 1,
            pair_moves: vec!["eb".to_owned()],
            thermal_order: "firstlast".to_owned(),
            start_orders: vec!["batteries_first".to_owned(), "vehicles_first".to_owned()],
            rule_starts: true,
            vehicle_frozen_view: true,
            warm_start_compare: true,
            warm_start_keep_margin_eur: 0.01,
            secure_targets: true,
            refine_factor: 4,
            random_starts: 4,
            random_start_noise: 0.3,
            max_passes: 8,
            time_budget_s: None,
            min_improvement_eur: 1e-9,
            appliance_joint_limit: 400,
            battery_pv_limitable: Vec::new(),
        }
    }
}

/// Returns `sorted(values)` of Python floats: CPython's `list.sort` with `<`, which leaves
/// NaN where its comparisons put it ([`pysort`]).
pub(crate) fn sorted_floats(values: &[f64]) -> Vec<f64> {
    pysort::sorted(values, |a, b| a < b)
}

impl SearchSettings {
    /// Validates the levels and returns the settings.
    ///
    /// Port of `settings.py:SearchSettings.__post_init__`.
    ///
    /// # Errors
    ///
    /// `ValueError` with the message of the reference: a level outside (0, 1] (NaN too),
    /// too few nodes, cells or corridor, start orders that are empty or name another
    /// order, another thermal order, a negative keep margin, an unknown pair move.
    pub fn checked(self) -> Result<Self, Error> {
        for (name, levels) in [
            ("discharge_levels", &self.discharge_levels),
            ("export_levels", &self.export_levels),
        ] {
            if levels.iter().any(|&level| !(0.0 < level && level <= 1.0)) {
                return Err(Error::value(format!("{name} must lie in (0, 1].")));
            }
        }
        for (name, lists) in [
            ("battery_discharge_levels", &self.battery_discharge_levels),
            ("battery_export_levels", &self.battery_export_levels),
        ] {
            for levels in lists {
                if levels.iter().any(|&level| !(0.0 < level && level <= 1.0)) {
                    return Err(Error::value(format!("{name} must lie in (0, 1].")));
                }
            }
        }
        if self.soc_nodes < 3 || self.pair_cells < 2 || self.pair_corridor < 1 {
            return Err(Error::value(
                "soc_nodes, pair_cells and pair_corridor are too small.",
            ));
        }
        if self.start_orders.is_empty()
            || self
                .start_orders
                .iter()
                .any(|order| order != "batteries_first" && order != "vehicles_first")
        {
            return Err(Error::value(
                "start_orders must name batteries_first and/or vehicles_first.",
            ));
        }
        if !["first", "last", "firstlast"].contains(&self.thermal_order.as_str()) {
            return Err(Error::value(
                "thermal_order must be first, last or firstlast.",
            ));
        }
        if self.warm_start_keep_margin_eur < 0.0 {
            return Err(Error::value(
                "warm_start_keep_margin_eur must not be negative.",
            ));
        }
        // sorted(set(...) - {...}): the set removes repeated names, sorted orders them by
        // code point.
        let mut unknown: Vec<&str> = self
            .pair_moves
            .iter()
            .map(String::as_str)
            .filter(|kind| !["ee", "eb", "bb"].contains(kind))
            .collect();
        unknown.sort_unstable();
        unknown.dedup();
        if !unknown.is_empty() {
            let names: Vec<String> = unknown.iter().map(|kind| pystr::repr(kind)).collect();
            return Err(Error::value(format!(
                "Unknown pair moves [{}].",
                names.join(", ")
            )));
        }
        Ok(self)
    }

    /// Returns the discharge ceilings of a battery, ascending (its own list or the common
    /// one).
    ///
    /// Port of `settings.py:SearchSettings.discharge_levels_of`.
    #[must_use]
    pub fn discharge_levels_of(&self, battery: usize) -> Vec<f64> {
        let own = &self.battery_discharge_levels;
        sorted_floats(if battery < own.len() {
            &own[battery]
        } else {
            &self.discharge_levels
        })
    }

    /// Returns the export levels of a battery, ascending (its own list or the common one).
    ///
    /// Port of `settings.py:SearchSettings.export_levels_of`.
    #[must_use]
    pub fn export_levels_of(&self, battery: usize) -> Vec<f64> {
        let own = &self.battery_export_levels;
        sorted_floats(if battery < own.len() {
            &own[battery]
        } else {
            &self.export_levels
        })
    }

    /// Returns whether PV charging of a battery may be switched off.
    ///
    /// Port of `settings.py:SearchSettings.pv_switchable_of`.
    #[must_use]
    pub fn pv_switchable_of(&self, battery: usize) -> bool {
        let own = &self.battery_pv_switchable;
        if battery < own.len() {
            own[battery]
        } else {
            self.pv_charge_switchable
        }
    }

    /// Returns whether a plan may limit the power a battery charges from PV (default no).
    ///
    /// Port of `settings.py:SearchSettings.pv_limitable_of`.
    #[must_use]
    pub fn pv_limitable_of(&self, battery: usize) -> bool {
        self.battery_pv_limitable
            .get(battery)
            .copied()
            .unwrap_or(false)
    }
}

/// Start slots a household appliance may use.
///
/// Port of the frozen dataclass `settings.py:ApplianceSchedule`. In the reference the
/// arrays of [`ApplianceSchedule::anywhere`] are one array for all cycles; here each cycle
/// has its own copy (nothing writes to them).
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ApplianceSchedule {
    /// Per cycle the allowed start slots, ascending.
    pub allowed_starts: Vec<Vec<i64>>,
    /// Minimum distance between the starts of consecutive cycles.
    pub min_gap_slots: i64,
    /// The same after a cycle that starts in slot 0, i.e. right away within the slot, which
    /// can end one slot later; `None` for `min_gap_slots`.
    pub first_gap_slots: Option<i64>,
}

impl ApplianceSchedule {
    /// Returns a schedule with the default gaps of the dataclass, 0 and `None`.
    #[must_use]
    pub fn new(allowed_starts: Vec<Vec<i64>>) -> Self {
        Self {
            allowed_starts,
            min_gap_slots: 0,
            first_gap_slots: None,
        }
    }

    /// Returns the first slot at which the next cycle may start after the one at `start`.
    ///
    /// Port of `settings.py:ApplianceSchedule.next_start`. The sum is one of Python ints: it
    /// does not overflow (a gap of `i64::MAX` after slot 1 is beyond every slot).
    #[must_use]
    pub fn next_start(&self, start: i64) -> i128 {
        let first = self.first_gap_slots.unwrap_or(self.min_gap_slots);
        i128::from(start)
            + i128::from(if start == 0 {
                first
            } else {
                self.min_gap_slots
            })
    }

    /// Returns whether a cycle may start at `slot` after one that starts at `previous`:
    /// `slot >= self.next_start(previous)`.
    #[must_use]
    pub fn starts_after(&self, slot: i64, previous: i64) -> bool {
        i128::from(slot) >= self.next_start(previous)
    }

    /// Returns the starts of a cycle that leave the gap to the next one at `following`, in
    /// their order.
    ///
    /// Port of `settings.py:ApplianceSchedule.starts_before`: a start in slot 0 fits if
    /// `next_start(0) <= following`, another one if it is at most
    /// `following - min_gap_slots`.
    #[must_use]
    pub fn starts_before(&self, allowed: &[i64], following: i64) -> Vec<i64> {
        let latest = i128::from(following) - i128::from(self.min_gap_slots);
        let first_fits = self.next_start(0) <= i128::from(following);
        allowed
            .iter()
            .copied()
            .filter(|&slot| {
                if slot == 0 {
                    first_fits
                } else {
                    i128::from(slot) <= latest
                }
            })
            .collect()
    }

    /// Returns how many cycles can run and, per cycle, the start slots that allow it.
    ///
    /// Port of `settings.py:ApplianceSchedule.runnable`. The slots are taken in the order
    /// they are given: the greedy placement takes the first of the slots that keep the
    /// gap, the window of a cycle ends at the last slot of the next window minus the gap.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for more cycles than lists of slots, and
    /// numpy's `IndexError` for a window left empty, which slots that do not ascend can
    /// give.
    pub fn runnable(&self, cycles: usize) -> Result<(usize, Vec<Vec<i64>>), Error> {
        let mut count = 0;
        let mut previous: Option<i64> = None;
        for cycle in 0..cycles {
            let mut allowed = tuple_item(&self.allowed_starts, cycle)?.clone();
            if let Some(previous) = previous {
                allowed.retain(|&slot| self.starts_after(slot, previous));
            }
            let Some(&first) = allowed.first() else {
                break;
            };
            previous = Some(first);
            count += 1;
        }
        let mut windows: Vec<Vec<i64>> = Vec::with_capacity(count);
        let mut latest: Option<i64> = None;
        for cycle in (0..count).rev() {
            let mut allowed = tuple_item(&self.allowed_starts, cycle)?.clone();
            if let Some(latest) = latest {
                allowed = self.starts_before(&allowed, latest);
            }
            let last = allowed.last().copied();
            windows.push(allowed);
            latest = Some(last.ok_or_else(|| Error::numpy_index(-1, 0, 0))?);
        }
        windows.reverse();
        Ok((count, windows))
    }

    /// Allows every start at which the cycle still fits into the horizon.
    ///
    /// Port of `settings.py:ApplianceSchedule.anywhere`. The default gap (`None`) is the
    /// length of the cycle, so cycles do not overlap.
    ///
    /// # Errors
    ///
    /// `IndexError("tuple index out of range")` for an appliance the problem does not have.
    pub fn anywhere(
        problem: &PlanningProblem,
        appliance: usize,
        min_gap_slots: Option<i64>,
    ) -> Result<Self, Error> {
        let length = signed(
            tuple_item(&problem.appliances, appliance)?
                .run_energy_wh
                .len(),
        );
        let stop = py::max(signed(problem.slots()) - length + 1, 0);
        let slots: Vec<i64> = (0..stop).collect();
        let gap = min_gap_slots.unwrap_or(length);
        let cycles = *tuple_item(&problem.appliance_cycles, appliance)?;
        Ok(Self {
            allowed_starts: vec![slots; cycles],
            min_gap_slots: gap,
            first_gap_slots: None,
        })
    }
}

/// Returns a count as the Python int it is.
pub(crate) fn signed(value: usize) -> i64 {
    i64::try_from(value).expect("a count of memory")
}

/// What the search may choose besides the levels: appliance start slots.
///
/// Port of the frozen dataclass `settings.py:SearchSpace`; [`SearchSpace::default`] (the
/// trait) is the default of the dataclass, no schedule.
#[derive(Debug, Clone, PartialEq, Eq, Default)]
pub struct SearchSpace {
    /// One schedule per appliance of the problem.
    pub appliances: Vec<ApplianceSchedule>,
}

impl SearchSpace {
    /// Returns a space that lets every appliance start anywhere.
    ///
    /// Port of `settings.py:SearchSpace.default`.
    ///
    /// # Errors
    ///
    /// None for a valid problem; see [`ApplianceSchedule::anywhere`].
    pub fn anywhere(problem: &PlanningProblem) -> Result<Self, Error> {
        Ok(Self {
            appliances: (0..problem.appliances.len())
                .map(|appliance| ApplianceSchedule::anywhere(problem, appliance, None))
                .collect::<Result<_, _>>()?,
        })
    }
}
