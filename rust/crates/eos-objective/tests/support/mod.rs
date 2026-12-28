//! Readers of recorded setups, settings and plans, and the recorded forms of the results,
//! shared by the golden tests of this crate.
//!
//! The cases of `Objective` name their problem, settings and plans
//! (`parity/targets/objectivescenarios.py`) and do not repeat them: the problems are the
//! results of `kernel/problem/scenario` and, with a tail, `objective/objective/problem`;
//! the settings those of `objective/objective/settings`; the plans those of
//! `kernel/simulate/plans` by position. [`Setups`] builds them from there.

#![allow(
    dead_code,
    unused_imports,
    reason = "each test binary uses another part of this module"
)]

#[path = "../../../eos-kernel/tests/support/mod.rs"]
pub mod kernel;

use std::collections::BTreeMap;

use eos_kernel::{Plan, PlanningProblem, PlanningProblemArgs};
use eos_models::inverter::InverterParams;
use eos_models::storage::StorageParams;
use eos_numeric::NdArray;
use eos_objective::Error as ObjectiveError;
use eos_objective::objective::{
    FullChargeTarget, Objective, ObjectiveBatch, ObjectiveBreakdown, ObjectiveSettings,
    TerminalValueSettings, ThermalObjectiveSettings, VehicleTarget,
};
use eos_objective::reserve::ReserveTargets;
use eos_objective::terminalvalue::ValueCurve;
use eos_parity::{Call, Case, Error, Mismatch, Value};

pub use kernel::common::{self, number, points};
pub use kernel::{int, replay};

/// Compares the outcome of a function of this crate with the recorded one.
pub fn compare_outcome<V: Into<Value>>(
    call: &Call,
    actual: Result<V, ObjectiveError>,
) -> Result<(), Mismatch> {
    match actual {
        Ok(value) => call.compare_result(value),
        Err(error) => compare_error(call, &error),
    }
}

/// Compares a failure of this crate with the recorded exception, see
/// [`common::compare_error`].
///
/// # Panics
///
/// If the failure is no exception of Python.
pub fn compare_error(call: &Call, error: &ObjectiveError) -> Result<(), Mismatch> {
    match error {
        ObjectiveError::Model(error) => common::compare_error(call, error),
        ObjectiveError::Key(_) => call.compare_raised(error),
    }
}

/// Returns a recorded int.
pub fn index(value: &Value) -> Result<usize, Error> {
    value.as_usize()
}

/// Returns the floats of a recorded optional array, `None` for `None`.
fn optional_array(value: &Value) -> Result<Option<Vec<f64>>, Error> {
    if value.is_null() {
        Ok(None)
    } else {
        value.to_f64s().map(Some)
    }
}

/// Returns a recorded `TerminalValueSettings`.
pub fn terminal_settings(value: &Value) -> Result<TerminalValueSettings, Error> {
    Ok(TerminalValueSettings {
        mode: value.get("mode")?.as_str()?.to_owned(),
        fixed_price_per_wh: number(value.get("fixed_price_per_wh")?)?,
        lookahead: value.get("lookahead")?.as_bool()?,
        window_slots: value.get("window_slots")?.as_i64()?,
        tail_charge_rates: common::floats(value.get("tail_charge_rates")?)?,
        tail_discharge_limit: number(value.get("tail_discharge_limit")?)?,
        tail_export_rates: common::floats(value.get("tail_export_rates")?)?,
        appliance_estimate_window_wh: optional_array(value.get("appliance_estimate_window_wh")?)?,
        appliance_estimate_tail_wh: optional_array(value.get("appliance_estimate_tail_wh")?)?,
        tail_pv_charge_switchable: value.get("tail_pv_charge_switchable")?.as_bool()?,
    })
}

/// Returns settings as the recorded `TerminalValueSettings`.
pub fn terminal_settings_value(settings: &TerminalValueSettings) -> Value {
    let optional = |values: &Option<Vec<f64>>| {
        values
            .as_ref()
            .map_or(Value::Null, |values| Value::from(values.as_slice()))
    };
    Value::map([
        ("mode", Value::from(settings.mode.as_str())),
        (
            "fixed_price_per_wh",
            Value::from(settings.fixed_price_per_wh),
        ),
        ("lookahead", Value::from(settings.lookahead)),
        ("window_slots", Value::from(settings.window_slots)),
        (
            "tail_charge_rates",
            Value::list(settings.tail_charge_rates.iter().copied()),
        ),
        (
            "tail_discharge_limit",
            Value::from(settings.tail_discharge_limit),
        ),
        (
            "tail_export_rates",
            Value::list(settings.tail_export_rates.iter().copied()),
        ),
        (
            "appliance_estimate_window_wh",
            optional(&settings.appliance_estimate_window_wh),
        ),
        (
            "appliance_estimate_tail_wh",
            optional(&settings.appliance_estimate_tail_wh),
        ),
        (
            "tail_pv_charge_switchable",
            Value::from(settings.tail_pv_charge_switchable),
        ),
    ])
}

/// Returns a recorded `ThermalObjectiveSettings`.
pub fn thermal_settings(value: &Value) -> Result<ThermalObjectiveSettings, Error> {
    Ok(ThermalObjectiveSettings {
        comfort_eur_per_kh: number(value.get("comfort_eur_per_kh")?)?,
        protection_eur_per_kh: number(value.get("protection_eur_per_kh")?)?,
        terminal_scale: number(value.get("terminal_scale")?)?,
    })
}

/// Returns settings as the recorded `ThermalObjectiveSettings`.
pub fn thermal_settings_value(settings: &ThermalObjectiveSettings) -> Value {
    Value::map([
        ("comfort_eur_per_kh", settings.comfort_eur_per_kh),
        ("protection_eur_per_kh", settings.protection_eur_per_kh),
        ("terminal_scale", settings.terminal_scale),
    ])
}

/// Returns a recorded `VehicleTarget`.
pub fn vehicle_target(value: &Value) -> Result<VehicleTarget, Error> {
    let deadline = value.get("deadline_slot")?;
    Ok(VehicleTarget {
        target_soc_pct: number(value.get("target_soc_pct")?)?,
        deadline_slot: if deadline.is_null() {
            None
        } else {
            Some(deadline.as_i64()?)
        },
        value_steps: points(value.get("value_steps")?)?,
    })
}

/// Returns a target as the recorded `VehicleTarget`.
pub fn vehicle_target_value(target: &VehicleTarget) -> Value {
    Value::map([
        ("target_soc_pct", Value::from(target.target_soc_pct)),
        (
            "deadline_slot",
            target.deadline_slot.map_or(Value::Null, Value::from),
        ),
        (
            "value_steps",
            Value::list(target.value_steps.iter().copied().map(common::pair)),
        ),
    ])
}

/// Returns a recorded `FullChargeTarget`.
pub fn full_charge_target(value: &Value) -> Result<FullChargeTarget, Error> {
    Ok(FullChargeTarget {
        target_soc_pct: number(value.get("target_soc_pct")?)?,
        deadline_slot: value.get("deadline_slot")?.as_i64()?,
        hold_slots: value.get("hold_slots")?.as_i64()?,
    })
}

/// Returns a target as the recorded `FullChargeTarget`.
pub fn full_charge_target_value(target: &FullChargeTarget) -> Value {
    Value::map([
        ("target_soc_pct", Value::from(target.target_soc_pct)),
        ("deadline_slot", Value::from(target.deadline_slot)),
        ("hold_slots", Value::from(target.hold_slots)),
    ])
}

/// Returns a recorded `ReserveTargets`.
pub fn reserve_targets(value: &Value) -> Result<ReserveTargets, Error> {
    Ok(ReserveTargets {
        floor_percent: common::floats(value.get("floor_percent")?)?,
        required_percent: common::floats(value.get("required_percent")?)?,
        relaxed_slots: value.get("relaxed_slots")?.as_i64()?,
    })
}

/// Returns a reserve as the recorded `ReserveTargets` (its tuples as lists).
pub fn reserve_targets_value(targets: &ReserveTargets) -> Value {
    Value::map([
        (
            "floor_percent",
            Value::list(targets.floor_percent.iter().copied()),
        ),
        (
            "required_percent",
            Value::list(targets.required_percent.iter().copied()),
        ),
        ("relaxed_slots", Value::from(targets.relaxed_slots)),
    ])
}

/// Returns the entries of a recorded tuple of optional targets.
fn optional_targets<T>(
    value: &Value,
    read: impl Fn(&Value) -> Result<T, Error>,
) -> Result<Vec<Option<T>>, Error> {
    value
        .as_list()?
        .iter()
        .map(|entry| {
            if entry.is_null() {
                Ok(None)
            } else {
                read(entry).map(Some)
            }
        })
        .collect()
}

/// Returns optional targets as the recorded tuple.
fn optional_targets_value<T>(targets: &[Option<T>], write: impl Fn(&T) -> Value) -> Value {
    Value::list(
        targets
            .iter()
            .map(|target| target.as_ref().map_or(Value::Null, &write)),
    )
}

/// Returns recorded `ObjectiveSettings`, `None` for `None`.
pub fn objective_settings(value: &Value) -> Result<Option<ObjectiveSettings>, Error> {
    if value.is_null() {
        return Ok(None);
    }
    Ok(Some(ObjectiveSettings {
        terminal_value: terminal_settings(value.get("terminal_value")?)?,
        vehicle_targets: optional_targets(value.get("vehicle_targets")?, vehicle_target)?,
        full_charge_targets: optional_targets(
            value.get("full_charge_targets")?,
            full_charge_target,
        )?,
        reserve_targets: optional_targets(value.get("reserve_targets")?, reserve_targets)?,
        vehicle_miss_eur_per_pct: number(value.get("vehicle_miss_eur_per_pct")?)?,
        full_charge_miss_eur_per_pct: number(value.get("full_charge_miss_eur_per_pct")?)?,
        reserve_miss_eur_per_pct_h: number(value.get("reserve_miss_eur_per_pct_h")?)?,
        ac_break_even_factor: number(value.get("ac_break_even_factor")?)?,
        import_limit_eur_per_kwh: number(value.get("import_limit_eur_per_kwh")?)?,
        thermal: thermal_settings(value.get("thermal")?)?,
    }))
}

/// Returns settings as the recorded `ObjectiveSettings`.
pub fn objective_settings_value(settings: &ObjectiveSettings) -> Value {
    Value::map([
        (
            "terminal_value",
            terminal_settings_value(&settings.terminal_value),
        ),
        (
            "vehicle_targets",
            optional_targets_value(&settings.vehicle_targets, vehicle_target_value),
        ),
        (
            "full_charge_targets",
            optional_targets_value(&settings.full_charge_targets, full_charge_target_value),
        ),
        (
            "reserve_targets",
            optional_targets_value(&settings.reserve_targets, reserve_targets_value),
        ),
        (
            "vehicle_miss_eur_per_pct",
            Value::from(settings.vehicle_miss_eur_per_pct),
        ),
        (
            "full_charge_miss_eur_per_pct",
            Value::from(settings.full_charge_miss_eur_per_pct),
        ),
        (
            "reserve_miss_eur_per_pct_h",
            Value::from(settings.reserve_miss_eur_per_pct_h),
        ),
        (
            "ac_break_even_factor",
            Value::from(settings.ac_break_even_factor),
        ),
        (
            "import_limit_eur_per_kwh",
            Value::from(settings.import_limit_eur_per_kwh),
        ),
        ("thermal", thermal_settings_value(&settings.thermal)),
    ])
}

/// Returns a breakdown as the recorded `ObjectiveBreakdown`.
pub fn breakdown_value(parts: &ObjectiveBreakdown) -> Value {
    Value::map([
        ("balance_eur", parts.balance_eur),
        ("terminal_value_eur", parts.terminal_value_eur),
        (
            "vehicle_target_penalty_eur",
            parts.vehicle_target_penalty_eur,
        ),
        ("full_charge_penalty_eur", parts.full_charge_penalty_eur),
        ("ac_break_even_penalty_eur", parts.ac_break_even_penalty_eur),
        ("import_limit_penalty_eur", parts.import_limit_penalty_eur),
        ("total_eur", parts.total_eur),
        ("comfort_penalty_eur", parts.comfort_penalty_eur),
        ("protection_penalty_eur", parts.protection_penalty_eur),
        ("heat_terminal_eur", parts.heat_terminal_eur),
        ("vehicle_value_eur", parts.vehicle_value_eur),
        ("reserve_penalty_eur", parts.reserve_penalty_eur),
    ])
}

/// Returns a batch as the recorded `ObjectiveBatch`.
pub fn batch_value(parts: &ObjectiveBatch) -> Value {
    let floats = |values: &Vec<f64>| Value::from(values.as_slice());
    Value::map([
        ("balance_eur", floats(&parts.balance_eur)),
        ("terminal_value_eur", floats(&parts.terminal_value_eur)),
        (
            "vehicle_target_penalty_eur",
            floats(&parts.vehicle_target_penalty_eur),
        ),
        (
            "full_charge_penalty_eur",
            floats(&parts.full_charge_penalty_eur),
        ),
        (
            "ac_break_even_penalty_eur",
            floats(&parts.ac_break_even_penalty_eur),
        ),
        (
            "import_limit_penalty_eur",
            floats(&parts.import_limit_penalty_eur),
        ),
        ("total_eur", floats(&parts.total_eur)),
        ("comfort_penalty_eur", floats(&parts.comfort_penalty_eur)),
        (
            "protection_penalty_eur",
            floats(&parts.protection_penalty_eur),
        ),
        ("heat_terminal_eur", floats(&parts.heat_terminal_eur)),
        ("vehicle_value_eur", floats(&parts.vehicle_value_eur)),
        ("reserve_penalty_eur", floats(&parts.reserve_penalty_eur)),
    ])
}

/// Returns a curve as the recorded dataclass `ValueCurve` (without trace, which the
/// reference does not compare; the cases that keep one record it with [`curve_fields`]).
pub fn curve_value(curve: &ValueCurve) -> Value {
    assert!(curve.trace.is_none(), "a curve recorded as a dataclass");
    Value::map([
        ("energy_wh", Value::from(curve.energy_wh.as_slice())),
        ("value_eur", Value::from(curve.value_eur.as_slice())),
        ("operating_eur", Value::from(curve.operating_eur.as_slice())),
        (
            "continuation_eur",
            Value::from(curve.continuation_eur.as_slice()),
        ),
        ("clamp_at_zero", Value::from(curve.clamp_at_zero)),
        ("residual_energy_wh", Value::from(curve.residual_energy_wh)),
        ("trace", Value::Null),
    ])
}

/// Returns a curve as the dict of `objective.curve_fields` in `parity/targets/objective.py`:
/// its fields, `empty`, and of its trace all but the load table, which is the kernel's
/// (`load_table` true: [`eos_objective::tailvalue::TailTrace::inputs`] takes the table of
/// the kernel).
pub fn curve_fields(curve: &ValueCurve) -> Value {
    let trace = curve.trace.as_ref().map_or(Value::Null, |trace| {
        Value::map([
            (
                "arrays",
                Value::list(
                    trace
                        .arrays
                        .iter()
                        .map(|array| Value::from(array.as_slice())),
                ),
            ),
            ("states", Value::from(trace.states.as_slice())),
            ("value_table", Value::from(&trace.value_table)),
            ("actions", Value::from(&trace.actions)),
            ("constants", Value::from(trace.constants.as_slice())),
            (
                "kernel_args",
                Value::list([
                    Value::from(&trace.s_fields),
                    Value::from(&trace.s_tables),
                    Value::from(&trace.s_rates),
                    Value::from(&trace.i_fields),
                    Value::from(&trace.curve_x),
                    Value::from(&trace.curve_y),
                ]),
            ),
            ("load_table", Value::from(true)),
            ("capacity_wh", Value::from(trace.capacity_wh)),
            ("min_soc_wh", Value::from(trace.min_soc_wh)),
            ("conversion", Value::from(trace.conversion)),
            ("slot_duration_h", Value::from(trace.slot_duration_h)),
            (
                "import_excess_eur_per_wh",
                Value::from(trace.import_excess_eur_per_wh),
            ),
        ])
    });
    Value::map([
        ("energy_wh", Value::from(curve.energy_wh.as_slice())),
        ("value_eur", Value::from(curve.value_eur.as_slice())),
        ("operating_eur", Value::from(curve.operating_eur.as_slice())),
        (
            "continuation_eur",
            Value::from(curve.continuation_eur.as_slice()),
        ),
        ("clamp_at_zero", Value::from(curve.clamp_at_zero)),
        ("residual_energy_wh", Value::from(curve.residual_energy_wh)),
        ("empty", Value::from(curve.empty())),
        ("trace", trace),
    ])
}

/// Returns a recorded `ValueCurve` without trace.
pub fn value_curve(value: &Value) -> Result<ValueCurve, Error> {
    assert!(value.get("trace")?.is_null(), "a curve without trace");
    Ok(ValueCurve {
        energy_wh: value.get("energy_wh")?.to_f64s()?,
        value_eur: value.get("value_eur")?.to_f64s()?,
        operating_eur: value.get("operating_eur")?.to_f64s()?,
        continuation_eur: value.get("continuation_eur")?.to_f64s()?,
        clamp_at_zero: value.get("clamp_at_zero")?.as_bool()?,
        residual_energy_wh: number(value.get("residual_energy_wh")?)?,
        trace: None,
    })
}

/// Returns an optional curve of a recorded dataclass field.
fn curve_points(points: Option<&Vec<(f64, f64)>>) -> Value {
    points.map_or(Value::Null, |points| {
        Value::list(points.iter().copied().map(common::pair))
    })
}

/// Returns an optional list of floats of a recorded dataclass field.
fn optional_list(values: Option<&Vec<f64>>) -> Value {
    values.map_or(Value::Null, |values| Value::list(values.iter().copied()))
}

/// Returns parameters as the recorded `StorageParams`.
pub fn storage_value(battery: &StorageParams) -> Value {
    Value::map([
        ("capacity_wh", Value::from(battery.capacity_wh)),
        ("initial_soc_pct", Value::from(battery.initial_soc_pct)),
        ("min_soc_pct", Value::from(battery.min_soc_pct)),
        ("max_soc_pct", Value::from(battery.max_soc_pct)),
        (
            "charging_efficiency",
            Value::from(battery.charging_efficiency),
        ),
        (
            "discharging_efficiency",
            Value::from(battery.discharging_efficiency),
        ),
        (
            "max_charge_power_w",
            Value::from(battery.max_charge_power_w),
        ),
        (
            "max_discharge_power_w",
            Value::from(battery.max_discharge_power_w),
        ),
        ("lcos_per_kwh", Value::from(battery.lcos_per_kwh)),
        (
            "charge_rates",
            Value::list(battery.charge_rates.iter().copied()),
        ),
        ("peak_shaving", Value::from(battery.peak_shaving)),
        (
            "charge_power_step_w",
            battery.charge_power_step_w.map_or(Value::Null, Value::from),
        ),
        (
            "charge_power_limit_w_by_soc",
            optional_list(battery.charge_power_limit_w_by_soc.as_ref()),
        ),
        (
            "discharge_power_limit_w_by_soc",
            optional_list(battery.discharge_power_limit_w_by_soc.as_ref()),
        ),
        (
            "charging_efficiency_curve",
            curve_points(battery.charging_efficiency_curve.as_ref()),
        ),
        (
            "discharging_efficiency_curve",
            curve_points(battery.discharging_efficiency_curve.as_ref()),
        ),
        ("is_vehicle", Value::from(battery.is_vehicle)),
        (
            "available",
            battery.available.as_ref().map_or(Value::Null, |available| {
                Value::list(available.iter().copied())
            }),
        ),
        (
            "discharge_floor_pct",
            optional_list(battery.discharge_floor_pct.as_ref()),
        ),
        (
            "full_charge_hold_slots",
            Value::from(battery.full_charge_hold_slots),
        ),
    ])
}

/// Returns parameters as the recorded `InverterParams`.
pub fn inverter_value(inverter: &InverterParams) -> Value {
    Value::map([
        ("max_power_w", Value::from(inverter.max_power_w)),
        (
            "battery_index",
            inverter.battery_index.map_or(Value::Null, int),
        ),
        (
            "dc_to_ac_efficiency",
            Value::from(inverter.dc_to_ac_efficiency),
        ),
        (
            "ac_to_dc_efficiency",
            Value::from(inverter.ac_to_dc_efficiency),
        ),
        (
            "dc_to_ac_efficiency_curve",
            curve_points(inverter.dc_to_ac_efficiency_curve.as_ref()),
        ),
        (
            "ac_to_dc_efficiency_curve",
            curve_points(inverter.ac_to_dc_efficiency_curve.as_ref()),
        ),
        (
            "max_ac_charge_power_w",
            inverter
                .max_ac_charge_power_w
                .map_or(Value::Null, Value::from),
        ),
        (
            "ac_charge_limits_total_charge",
            Value::from(inverter.ac_charge_limits_total_charge),
        ),
        (
            "dc_to_ac_efficiency_reference_load_fraction",
            Value::from(inverter.dc_to_ac_efficiency_reference_load_fraction),
        ),
        ("standby_power_w", Value::from(inverter.standby_power_w)),
    ])
}

/// Returns the entry `index` of an array along its first dimension.
fn entry<T: Copy>(array: &NdArray<T>, index: usize) -> NdArray<T> {
    let shape = &array.shape()[1..];
    let size: usize = shape.iter().product();
    let values = array.as_slice()[index * size..(index + 1) * size].to_vec();
    NdArray::from_vec(shape, values).expect("the values of the shape")
}

/// The four tail forecasts of a problem.
const TAIL_FIELDS: [&str; 4] = [
    "tail_pv_wh",
    "tail_load_wh",
    "tail_import_price_per_wh",
    "tail_feed_in_tariff_per_wh",
];

/// The problems, settings and plans of `parity/targets/objectivescenarios.py`, and the
/// objectives of the setups, each built once.
///
/// The problems live as long as the test (they are leaked), so that an objective, which
/// borrows its problem, can be kept with them.
pub struct Setups {
    scenarios: kernel::Scenarios,
    tailed: BTreeMap<String, Value>,
    settings: BTreeMap<String, Value>,
    plans: BTreeMap<String, Vec<Plan>>,
    problems: BTreeMap<String, &'static PlanningProblem>,
    objectives: BTreeMap<(String, String), &'static Objective<'static>>,
}

impl Setups {
    /// Inspects the cases that hold the problems, settings and plans.
    pub fn load() -> Result<Self, Error> {
        let mut tailed = BTreeMap::new();
        // Inspected, not loaded: `problems_with_a_tail` replays the case.
        for call in &Case::inspect("objective/objective/problem")?.calls {
            let result = call.result().expect("a problem is built").clone();
            tailed.insert(call.arg("name")?.as_str()?.to_owned(), result);
        }
        let mut settings = BTreeMap::new();
        // Inspected, not loaded: `settings_are_read_as_recorded` replays the case.
        for call in &Case::inspect("objective/objective/settings")?.calls {
            if let Some(result) = call.result() {
                settings.insert(call.label.clone(), result.clone());
            }
        }
        let mut plans = BTreeMap::new();
        // Inspected, not replayed: the random plans the kernel cases use (the kernel
        // tests read them the same way).
        for call in &Case::inspect("kernel/simulate/plans")?.calls {
            let stacked = call.result().expect("the plans are recorded");
            let floats = |name: &str| stacked.get(name)?.to_ndarray_f64();
            let grid_charge = floats("battery_grid_charge")?;
            let discharge_limit = floats("battery_discharge_limit")?;
            let pv_charge = floats("battery_pv_charge")?;
            let export = floats("battery_export")?;
            let vehicle_charge = floats("vehicle_charge")?;
            let starts = stacked.get("appliance_starts")?.to_ndarray_i64()?;
            let heat = floats("thermal_heat_w")?;
            let of_problem = (0..grid_charge.shape()[0])
                .map(|position| {
                    let mut plan = Plan::new(
                        entry(&grid_charge, position),
                        entry(&discharge_limit, position),
                        entry(&pv_charge, position),
                        entry(&export, position),
                        entry(&vehicle_charge, position),
                        entry(&starts, position),
                    );
                    plan.thermal_heat_w = entry(&heat, position);
                    plan
                })
                .collect();
            plans.insert(call.arg("scenario")?.as_str()?.to_owned(), of_problem);
        }
        Ok(Self {
            scenarios: kernel::Scenarios::load()?,
            tailed,
            settings,
            plans,
            problems: BTreeMap::new(),
            objectives: BTreeMap::new(),
        })
    }

    /// Returns the names of the problems with a tail.
    pub fn tailed_names(&self) -> Vec<String> {
        self.tailed.keys().cloned().collect()
    }

    /// Returns the constructor arguments of a problem: those of its base problem, and for
    /// `<base>+tail` the recorded tail forecasts (random inputs of the recorder).
    ///
    /// # Panics
    ///
    /// If there is no problem of that name.
    pub fn args(&self, name: &str) -> Result<PlanningProblemArgs, Error> {
        let base = name.split('+').next().expect("a name");
        let mut args = self.scenarios.args(base)?;
        if base != name {
            let recorded = self
                .tailed
                .get(name)
                .unwrap_or_else(|| panic!("no problem {name:?}"));
            for field in TAIL_FIELDS {
                kernel::change_arguments(
                    &mut args,
                    &Value::map([(field, recorded.get(field)?.clone())]),
                )?;
            }
        }
        Ok(args)
    }

    /// Returns the problem with the given name.
    ///
    /// # Panics
    ///
    /// If there is no problem of that name or it is not valid: Python built it.
    pub fn problem(&mut self, name: &str) -> Result<&'static PlanningProblem, Error> {
        if let Some(problem) = self.problems.get(name) {
            return Ok(problem);
        }
        let problem = PlanningProblem::new(self.args(name)?).expect("a recorded problem");
        let problem: &'static PlanningProblem = Box::leak(Box::new(problem));
        self.problems.insert(name.to_owned(), problem);
        Ok(problem)
    }

    /// Returns the recorded settings of a setup.
    ///
    /// # Panics
    ///
    /// If the settings of the setup were not recorded.
    pub fn settings(
        &self,
        problem: &str,
        settings: &str,
    ) -> Result<Option<ObjectiveSettings>, Error> {
        let label = format!("{problem}: {settings}");
        let recorded = self
            .settings
            .get(&label)
            .unwrap_or_else(|| panic!("no settings {label:?}"));
        objective_settings(recorded)
    }

    /// Builds the objective of a setup.
    pub fn build(
        &mut self,
        problem: &str,
        settings: &str,
    ) -> Result<Result<Objective<'static>, ObjectiveError>, Error> {
        let chosen = self.settings(problem, settings)?;
        let problem = self.problem(problem)?;
        Ok(Objective::new(problem, chosen))
    }

    /// Returns the objective of a setup (built once).
    ///
    /// # Panics
    ///
    /// If the constructor fails: the setups of the accessor cases are valid.
    pub fn objective(
        &mut self,
        problem: &str,
        settings: &str,
    ) -> Result<&'static Objective<'static>, Error> {
        let key = (problem.to_owned(), settings.to_owned());
        if let Some(objective) = self.objectives.get(&key) {
            return Ok(objective);
        }
        let built = self
            .build(problem, settings)?
            .unwrap_or_else(|error| panic!("{problem}: {settings}: {error}"));
        let built: &'static Objective<'static> = Box::leak(Box::new(built));
        self.objectives.insert(key, built);
        Ok(built)
    }

    /// Returns the objective a call names in its arguments `problem` and `settings`.
    pub fn of(&mut self, call: &Call) -> Result<&'static Objective<'static>, Error> {
        let problem = call.arg("problem")?.as_str()?.to_owned();
        let settings = call.arg("settings")?.as_str()?.to_owned();
        self.objective(&problem, &settings)
    }

    /// Returns a plan of a problem: a random plan of its base problem by position, the idle
    /// plan for `None`.
    pub fn plan(&mut self, problem: &str, choice: &Value) -> Result<Plan, Error> {
        if choice.is_null() {
            let problem = self.problem(problem)?;
            return Ok(Plan::idle(problem).expect("the arrays of a small problem"));
        }
        let base = problem.split('+').next().expect("a name");
        Ok(self.plans[base][choice.as_usize()?].clone())
    }

    /// Returns the plans of a batch call: its arguments `plans` and `shared_heat`.
    pub fn plans(
        &mut self,
        problem: &str,
        call: &Call,
        shared_heat: bool,
    ) -> Result<Vec<Plan>, Error> {
        let mut chosen = call
            .arg("plans")?
            .as_list()?
            .iter()
            .map(|choice| self.plan(problem, choice))
            .collect::<Result<Vec<_>, _>>()?;
        if shared_heat && let Some((first, others)) = chosen.split_first_mut() {
            for plan in others {
                plan.thermal_heat_w = first.thermal_heat_w.clone();
            }
        }
        Ok(chosen)
    }
}
