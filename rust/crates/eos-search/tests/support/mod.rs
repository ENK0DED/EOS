//! Readers of recorded problems, objectives, settings and plans of the search, and the
//! recorded forms of its results, shared by the golden tests of this crate.
//!
//! The cases name their problem, objective settings and search settings
//! (`parity/targets/searchscenarios.py`): the problems are those of the objective cases
//! and `<problem>~<variant>` with the fields of `search/basics/variant`; the objective
//! settings those of `search/basics/objective_settings`; the search settings the fields of
//! `search/basics/settings` by label. [`Search`] builds them from there.

#![allow(
    dead_code,
    unused_imports,
    reason = "each test binary uses another part of this module"
)]

#[path = "../../../eos-objective/tests/support/mod.rs"]
pub mod objective;

use std::collections::BTreeMap;

use eos_kernel::{Plan, PlanningProblem};
use eos_models::thermal::ThermalParams;
use eos_objective::objective::Objective;
use eos_parity::{Array, Call, Case, Error, Mismatch, Value};
use eos_search::actions::ActionTable;
use eos_search::checks::Violation;
use eos_search::settings::{ApplianceSchedule, SearchSettings, SearchSpace};

pub use objective::kernel::{self, plan, plan_value};
pub use objective::{common, int, number, replay};

/// Compares the outcome of a function of this crate with the recorded one.
pub fn compare_outcome<V: Into<Value>>(
    call: &Call,
    actual: Result<V, eos_search::Error>,
) -> Result<(), Mismatch> {
    match actual {
        Ok(value) => call.compare_result(value),
        Err(error) => compare_error(call, &error),
    }
}

/// Compares a failure of this crate with the recorded exception.
///
/// # Panics
///
/// If the failure is no exception of Python.
pub fn compare_error(call: &Call, error: &eos_search::Error) -> Result<(), Mismatch> {
    match error {
        eos_search::Error::Objective(error) => objective::compare_error(call, error),
        eos_search::Error::Runtime(_)
        | eos_search::Error::Recursion(_)
        | eos_search::Error::Type(_) => call.compare_raised(error),
    }
}

/// Returns recorded strings.
pub fn strings(value: &Value) -> Result<Vec<String>, Error> {
    value
        .as_list()?
        .iter()
        .map(|item| Ok(item.as_str()?.to_owned()))
        .collect()
}

/// Returns a recorded list of lists of numbers.
pub fn float_lists(value: &Value) -> Result<Vec<Vec<f64>>, Error> {
    value.as_list()?.iter().map(common::floats).collect()
}

/// Returns search settings: the defaults with the recorded fields replaced, unchecked.
///
/// # Panics
///
/// For a field `SearchSettings` does not have.
pub fn search_settings(fields: &Value) -> Result<SearchSettings, Error> {
    let mut settings = SearchSettings::default();
    change_settings(&mut settings, fields)?;
    Ok(settings)
}

/// Replaces the recorded fields of search settings, unchecked.
///
/// # Panics
///
/// For a field `SearchSettings` does not have.
pub fn change_settings(settings: &mut SearchSettings, fields: &Value) -> Result<(), Error> {
    for (name, value) in fields.as_map()? {
        match name.as_str() {
            "discharge_levels" => settings.discharge_levels = common::floats(value)?,
            "export_levels" => settings.export_levels = common::floats(value)?,
            "pv_charge_switchable" => settings.pv_charge_switchable = value.as_bool()?,
            "battery_discharge_levels" => settings.battery_discharge_levels = float_lists(value)?,
            "battery_export_levels" => settings.battery_export_levels = float_lists(value)?,
            "battery_pv_switchable" => {
                settings.battery_pv_switchable = value
                    .as_list()?
                    .iter()
                    .map(Value::as_bool)
                    .collect::<Result<_, _>>()?;
            }
            "soc_nodes" => settings.soc_nodes = value.as_i64()?,
            "soc_nodes_max" => settings.soc_nodes_max = value.as_i64()?,
            "dp_transitions" => settings.dp_transitions = value.as_i64()?,
            "pair_levels" => settings.pair_levels = value.as_i64()?,
            "pair_cells" => settings.pair_cells = value.as_i64()?,
            "pair_corridor" => settings.pair_corridor = value.as_i64()?,
            "pair_moves" => settings.pair_moves = strings(value)?,
            "thermal_order" => settings.thermal_order = value.as_str()?.to_owned(),
            "start_orders" => settings.start_orders = strings(value)?,
            "rule_starts" => settings.rule_starts = value.as_bool()?,
            "vehicle_frozen_view" => settings.vehicle_frozen_view = value.as_bool()?,
            "warm_start_compare" => settings.warm_start_compare = value.as_bool()?,
            "warm_start_keep_margin_eur" => settings.warm_start_keep_margin_eur = number(value)?,
            "secure_targets" => settings.secure_targets = value.as_bool()?,
            "refine_factor" => settings.refine_factor = value.as_i64()?,
            "random_starts" => settings.random_starts = value.as_i64()?,
            "random_start_noise" => settings.random_start_noise = number(value)?,
            "max_passes" => settings.max_passes = value.as_i64()?,
            "time_budget_s" => {
                settings.time_budget_s = if value.is_null() {
                    None
                } else {
                    Some(number(value)?)
                };
            }
            "min_improvement_eur" => settings.min_improvement_eur = number(value)?,
            "appliance_joint_limit" => settings.appliance_joint_limit = value.as_i64()?,
            "battery_pv_limitable" => {
                settings.battery_pv_limitable = value
                    .as_list()?
                    .iter()
                    .map(Value::as_bool)
                    .collect::<Result<_, _>>()?;
            }
            other => panic!("SearchSettings has no field {other:?}"),
        }
    }
    Ok(())
}

/// Returns a list of floats as the recorded tuple.
pub fn float_tuple(values: &[f64]) -> Value {
    Value::list(values.iter().copied().map(Value::from))
}

/// Returns search settings as the recorded dataclass.
pub fn settings_value(settings: &SearchSettings) -> Value {
    let lists = |lists: &[Vec<f64>]| Value::list(lists.iter().map(|list| float_tuple(list)));
    let names = |names: &[String]| Value::list(names.iter().map(|name| Value::from(name.as_str())));
    Value::map([
        ("discharge_levels", float_tuple(&settings.discharge_levels)),
        ("export_levels", float_tuple(&settings.export_levels)),
        (
            "pv_charge_switchable",
            Value::from(settings.pv_charge_switchable),
        ),
        (
            "battery_discharge_levels",
            lists(&settings.battery_discharge_levels),
        ),
        (
            "battery_export_levels",
            lists(&settings.battery_export_levels),
        ),
        (
            "battery_pv_switchable",
            Value::list(
                settings
                    .battery_pv_switchable
                    .iter()
                    .copied()
                    .map(Value::from),
            ),
        ),
        ("soc_nodes", Value::from(settings.soc_nodes)),
        ("soc_nodes_max", Value::from(settings.soc_nodes_max)),
        ("dp_transitions", Value::from(settings.dp_transitions)),
        ("pair_levels", Value::from(settings.pair_levels)),
        ("pair_cells", Value::from(settings.pair_cells)),
        ("pair_corridor", Value::from(settings.pair_corridor)),
        ("pair_moves", names(&settings.pair_moves)),
        (
            "thermal_order",
            Value::from(settings.thermal_order.as_str()),
        ),
        ("start_orders", names(&settings.start_orders)),
        ("rule_starts", Value::from(settings.rule_starts)),
        (
            "vehicle_frozen_view",
            Value::from(settings.vehicle_frozen_view),
        ),
        (
            "warm_start_compare",
            Value::from(settings.warm_start_compare),
        ),
        (
            "warm_start_keep_margin_eur",
            Value::from(settings.warm_start_keep_margin_eur),
        ),
        ("secure_targets", Value::from(settings.secure_targets)),
        ("refine_factor", Value::from(settings.refine_factor)),
        ("random_starts", Value::from(settings.random_starts)),
        (
            "random_start_noise",
            Value::from(settings.random_start_noise),
        ),
        ("max_passes", Value::from(settings.max_passes)),
        (
            "time_budget_s",
            settings.time_budget_s.map_or(Value::Null, Value::from),
        ),
        (
            "min_improvement_eur",
            Value::from(settings.min_improvement_eur),
        ),
        (
            "appliance_joint_limit",
            Value::from(settings.appliance_joint_limit),
        ),
        (
            "battery_pv_limitable",
            Value::list(
                settings
                    .battery_pv_limitable
                    .iter()
                    .copied()
                    .map(Value::from),
            ),
        ),
    ])
}

/// Returns the recorded start slots of a schedule: a list of int arrays or lists.
pub fn slot_lists(value: &Value) -> Result<Vec<Vec<i64>>, Error> {
    value
        .as_list()?
        .iter()
        .map(|slots| match slots {
            Value::List(items) => items.iter().map(Value::as_i64).collect(),
            other => other.to_i64s(),
        })
        .collect()
}

/// Returns a recorded gap after a cycle in slot 0: `None` for none of its own.
pub fn first_gap(value: &Value) -> Result<Option<i64>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        value.as_i64().map(Some)
    }
}

/// Returns a schedule of a call: its arguments `allowed`, `gap` and, where the wrapper has
/// it, `first`.
pub fn schedule_of(call: &Call) -> Result<ApplianceSchedule, Error> {
    Ok(ApplianceSchedule {
        allowed_starts: slot_lists(call.arg("allowed")?)?,
        min_gap_slots: call.arg("gap")?.as_i64()?,
        first_gap_slots: match call.arg("first") {
            Ok(first) => first_gap(first)?,
            Err(_) => None,
        },
    })
}

/// Returns a space from recorded schedules: a list of `(allowed starts, gap)` or
/// `(allowed starts, gap, first gap)`, `None` for the default space.
pub fn space(value: &Value) -> Result<Option<SearchSpace>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    let appliances = value
        .as_list()?
        .iter()
        .map(|schedule| {
            let parts = schedule.as_list()?;
            Ok(ApplianceSchedule {
                allowed_starts: slot_lists(&parts[0])?,
                min_gap_slots: parts[1].as_i64()?,
                first_gap_slots: match parts.get(2) {
                    Some(first) => first_gap(first)?,
                    None => None,
                },
            })
        })
        .collect::<Result<_, Error>>()?;
    Ok(Some(SearchSpace { appliances }))
}

/// Returns slots as the recorded int64 array.
pub fn slots_value(slots: &[i64]) -> Value {
    Value::from(slots.to_vec())
}

/// Returns a schedule as the recorded dataclass.
pub fn schedule_value(schedule: &ApplianceSchedule) -> Value {
    Value::map([
        (
            "allowed_starts",
            Value::list(
                schedule
                    .allowed_starts
                    .iter()
                    .map(|slots| slots_value(slots)),
            ),
        ),
        ("min_gap_slots", Value::from(schedule.min_gap_slots)),
        (
            "first_gap_slots",
            schedule.first_gap_slots.map_or(Value::Null, Value::from),
        ),
    ])
}

/// Returns a space as the recorded dataclass.
pub fn space_value(space: &SearchSpace) -> Value {
    Value::map([(
        "appliances",
        Value::list(space.appliances.iter().map(schedule_value)),
    )])
}

/// Returns an action table as the recorded dataclass.
pub fn table_value(table: &ActionTable) -> Value {
    Value::map([
        ("values", Value::from(&table.values)),
        (
            "valid",
            Value::from(Array::from_u8(table.valid.shape(), table.valid.as_slice())),
        ),
        ("extra", Value::from(&table.extra)),
    ])
}

/// Returns a violation as the recorded dataclass.
pub fn violation_value(violation: &Violation) -> Value {
    Value::map([
        ("device", Value::from(violation.device.as_str())),
        ("index", Value::from(violation.index)),
        ("slot", Value::from(violation.slot)),
        ("reason", Value::from(violation.reason.as_str())),
    ])
}

/// Returns a thermal device as the recorder writes a `ThermalParams` whose kernel arrays
/// are not cached yet (`_arrays` is `None`).
pub fn thermal_value(unit: &ThermalParams) -> Value {
    let series = |values: &[f64]| Value::from(values);
    let optional =
        |values: Option<&eos_numeric::NdArray<f64>>| values.map_or(Value::Null, Value::from);
    Value::map([
        (
            "initial_temperature_c",
            series(unit.initial_temperature_c()),
        ),
        ("dynamics_a", Value::from(unit.dynamics_a())),
        ("dynamics_b", Value::from(unit.dynamics_b())),
        ("dynamics_e", Value::from(unit.dynamics_e())),
        ("outdoor_c", series(unit.outdoor_c())),
        ("slot_hours", series(unit.slot_hours())),
        ("comfort_min_c", series(unit.comfort_min_c())),
        ("comfort_max_c", series(unit.comfort_max_c())),
        ("operating_heat_w", Value::from(unit.operating_heat_w())),
        (
            "operating_electric_w",
            Value::from(unit.operating_electric_w()),
        ),
        ("operating_count", Value::from(unit.operating_count())),
        ("capacity_wh_per_k", series(unit.capacity_wh_per_k())),
        (
            "reference_temperature_c",
            series(unit.reference_temperature_c()),
        ),
        ("protection_min_c", series(unit.protection_min_c())),
        (
            "blocked",
            Value::Array(Array::from_bool(&[unit.blocked().len()], unit.blocked())),
        ),
        ("fixed_power_w", series(unit.fixed_power_w())),
        ("initial_running", Value::from(unit.initial_running())),
        (
            "running_auxiliary_power_w",
            Value::from(unit.running_auxiliary_power_w()),
        ),
        ("startup_energy_wh", Value::from(unit.startup_energy_wh())),
        ("startup_warmup_s", Value::from(unit.startup_warmup_s())),
        (
            "max_electric_power_w",
            Value::from(unit.max_electric_power_w()),
        ),
        ("reference_heat_w", Value::from(unit.reference_heat_w())),
        ("expected_heat_w", Value::from(unit.expected_heat_w())),
        (
            "expected_slot_heat_w",
            unit.expected_slot_heat_w().map_or(Value::Null, Value::from),
        ),
        ("under_weight", Value::from(unit.under_weight())),
        ("name", Value::from(unit.name())),
        (
            "defrost_rate_per_hour",
            optional(unit.defrost_rate_per_hour()),
        ),
        ("defrost_electric_w", optional(unit.defrost_electric_w())),
        (
            "defrost_flags",
            Value::list(
                unit.defrost_flags()
                    .iter()
                    .map(|flag| Value::from(flag.as_str())),
            ),
        ),
        ("_arrays", Value::Null),
    ])
}

/// Returns a plan or `None` (the reference returned the plan it was given).
pub fn optional_plan_value(plan: Option<&Plan>) -> Value {
    plan.map_or(Value::Null, plan_value)
}

/// The problems, objectives and settings of `parity/targets/searchscenarios.py` by name.
pub struct Search {
    setups: objective::Setups,
    variants: BTreeMap<String, Value>,
    objective_settings: BTreeMap<String, Value>,
    settings: BTreeMap<String, Value>,
    problems: BTreeMap<String, &'static PlanningProblem>,
    objectives: BTreeMap<(String, String), &'static Objective<'static>>,
}

impl Search {
    /// Inspects the cases that hold the variants and the settings.
    pub fn load() -> Result<Self, Error> {
        let mut variants = BTreeMap::new();
        // Inspected, not loaded: `variants_are_read_as_recorded` replays the case.
        for call in &Case::inspect("search/basics/variant")?.calls {
            let result = call.result().expect("a variant is built").clone();
            variants.insert(call.label.clone(), result);
        }
        let mut objective_settings = BTreeMap::new();
        // Inspected, not loaded: `objective_settings_are_read_as_recorded` replays it.
        for call in &Case::inspect("search/basics/objective_settings")?.calls {
            let result = call.result().expect("settings are built").clone();
            objective_settings.insert(call.label.clone(), result);
        }
        let mut settings = BTreeMap::new();
        // Inspected, not loaded: `settings_are_checked_like_python` replays the case.
        for call in &Case::inspect("search/basics/settings")?.calls {
            settings.insert(call.label.clone(), call.arg("fields")?.clone());
        }
        Ok(Self {
            setups: objective::Setups::load()?,
            variants,
            objective_settings,
            settings,
            problems: BTreeMap::new(),
            objectives: BTreeMap::new(),
        })
    }

    /// Returns the problem with the given name (built once).
    ///
    /// # Panics
    ///
    /// If there is no problem of that name or it is not valid: Python built it.
    pub fn problem(&mut self, name: &str) -> Result<&'static PlanningProblem, Error> {
        if let Some(problem) = self.problems.get(name) {
            return Ok(problem);
        }
        let Some((base, _)) = name.split_once('~') else {
            return self.setups.problem(name);
        };
        let mut args = self.setups.args(base)?;
        let changes = self
            .variants
            .get(name)
            .unwrap_or_else(|| panic!("no variant {name:?}"));
        kernel::change_arguments(&mut args, changes)?;
        let problem = PlanningProblem::new(args).expect("a recorded problem");
        let problem: &'static PlanningProblem = Box::leak(Box::new(problem));
        self.problems.insert(name.to_owned(), problem);
        Ok(problem)
    }

    /// Returns the problem a call names in its argument `problem`.
    pub fn problem_of(&mut self, call: &Call) -> Result<&'static PlanningProblem, Error> {
        self.problem(call.arg("problem")?.as_str()?)
    }

    /// Returns the objective of a problem with objective settings by name (built once).
    ///
    /// # Panics
    ///
    /// If the setup was not recorded or the constructor fails.
    pub fn objective(
        &mut self,
        problem: &str,
        settings: &str,
    ) -> Result<&'static Objective<'static>, Error> {
        let key = (problem.to_owned(), settings.to_owned());
        if let Some(objective) = self.objectives.get(&key) {
            return Ok(objective);
        }
        // `objective_settings` takes the settings of the problem a variant is made from
        let label = format!("{problem}: {settings}");
        let base = problem.split('~').next().unwrap_or(problem);
        let recorded = self
            .objective_settings
            .get(&label)
            .or_else(|| self.objective_settings.get(&format!("{base}: {settings}")))
            .unwrap_or_else(|| panic!("no objective settings {label:?}"));
        let chosen = objective::objective_settings(recorded)?;
        let built = Objective::new(self.problem(problem)?, chosen)
            .unwrap_or_else(|error| panic!("{label}: {error}"));
        let built: &'static Objective<'static> = Box::leak(Box::new(built));
        self.objectives.insert(key, built);
        Ok(built)
    }

    /// Returns the search settings of the given name, checked.
    ///
    /// # Panics
    ///
    /// If there are no settings of that name or they are not valid.
    pub fn settings(&self, name: &str) -> Result<SearchSettings, Error> {
        let fields = self
            .settings
            .get(name)
            .unwrap_or_else(|| panic!("no search settings {name:?}"));
        Ok(search_settings(fields)?
            .checked()
            .expect("settings the cases use are valid"))
    }

    /// Returns the search settings of the given name with the fields of `changes`
    /// replaced (`dataclasses.replace`), checked.
    ///
    /// # Panics
    ///
    /// If there are no settings of that name or the result is not valid.
    pub fn settings_with(&self, name: &str, changes: &Value) -> Result<SearchSettings, Error> {
        let mut settings = self.settings(name)?;
        change_settings(&mut settings, changes)?;
        Ok(settings
            .checked()
            .expect("settings the cases use are valid"))
    }

    /// Returns the search settings a call names in an argument, `None` for `None`.
    pub fn optional_settings(&self, value: &Value) -> Result<Option<SearchSettings>, Error> {
        if value.is_null() {
            Ok(None)
        } else {
            self.settings(value.as_str()?).map(Some)
        }
    }
}
