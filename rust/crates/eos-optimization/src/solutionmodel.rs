//! The native solution of the optimizer as a serializable record: the models of
//! `optimization/solutionmodel.py` on `eos-pydantic`, so that their dumps are those of
//! pydantic. `TailPlanSlot` and `TailDiagnostics` are the structs of `eos-objective`,
//! converted here into the models.
//!
//! The descriptions of the fields (their JSON schema) are not ported: only the types,
//! defaults and the order of the fields, which make the dumps.

use std::sync::{Arc, OnceLock};

use num_traits::FromPrimitive;

use eos_coremodel::pydantic::{pydantic_base_config, pydantic_base_model};
use eos_objective::solutionmodel::{TailDiagnostics, TailPlanSlot};
use eos_pydantic::schema::{Config, Extra, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, Int, Value};

use crate::error::{Error, Result};
use crate::task::PlanningWarning;

/// The module of the models.
pub const MODULE: &str = "akkudoktoreos.optimization.solutionmodel";

fn model(name: &str) -> ModelBuilder {
    pydantic_base_model(name).module(MODULE)
}

fn list_of(item: Type) -> (Type, Field) {
    (
        Type::list(item),
        Field::factory("list", || Value::List(Vec::new())),
    )
}

fn dict_of(value: Type) -> (Type, Field) {
    (
        Type::Dict(Box::new(Type::Str), Box::new(value)),
        Field::factory("dict", || Value::Dict(Dict::new())),
    )
}

fn build(
    cell: &'static OnceLock<Arc<ModelClass>>,
    f: impl FnOnce() -> ModelBuilder,
) -> &'static Arc<ModelClass> {
    cell.get_or_init(|| f().build())
}

/// `StorageControlLimits`.
#[must_use]
pub fn storage_control_limits() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        model("StorageControlLimits")
            .field("capacity_wh", Type::Float, Field::required())
            .field("initial_soc_percentage", Type::Float, Field::required())
            .field("min_soc_percentage", Type::Float, Field::required())
            .field("max_charge_power_w", Type::Float, Field::required())
            .field("max_discharge_power_w", Type::Float, Field::required())
            .field(
                "max_grid_charge_power_dc_w",
                Type::optional(Type::Float),
                Field::default(Value::None),
            )
            .field("discharging_efficiency", Type::Float, Field::required())
    })
}

/// `PlanningWarning`.
#[must_use]
pub fn planning_warning() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let (devices, devices_field) = list_of(Type::Str);
        model("PlanningWarning")
            .field("code", Type::Str, Field::required())
            .field("message", Type::Str, Field::required())
            .field("devices", devices, devices_field)
    })
}

/// `TailPlanSlot`.
#[must_use]
pub fn tail_plan_slot() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let mut builder = model("TailPlanSlot")
            .field("slot", Type::Int, Field::required())
            .field("hour_from_start", Type::Float, Field::required())
            .field("action", Type::Str, Field::required())
            .field(
                "alternative_action",
                Type::Str,
                Field::default(Value::from("")),
            )
            .field(
                "decision_margin_euro",
                Type::Float,
                Field::default(Value::Float(0.0)),
            );
        for name in [
            "soc_start_percentage",
            "soc_end_percentage",
            "pv_wh",
            "load_wh",
            "grid_import_wh",
            "grid_export_wh",
            "battery_charge_wh",
            "battery_discharge_wh",
            "import_price_euro_per_kwh",
            "feed_in_tariff_euro_per_kwh",
            "slot_value_euro",
            "remaining_value_euro",
            "ac_charge_factor",
        ] {
            builder = builder.field(name, Type::Float, Field::required());
        }
        builder
            .field("dc_charge_allowed", Type::Int, Field::required())
            .field("discharge_allowed", Type::Int, Field::required())
            .field("battery_grid_export_factor", Type::Float, Field::required())
    })
}

/// `TailDiagnostics`.
#[must_use]
pub fn tail_diagnostics() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let int = || Field::default(Value::from(0_i64));
        let float = || Field::default(Value::Float(0.0));
        model("TailDiagnostics")
            .field("slots", Type::Int, int())
            .field("slot_hours", Type::Float, float())
            .field("soc_grid_points", Type::Int, int())
            .field("min_import_price_euro_per_kwh", Type::Float, float())
            .field("max_import_price_euro_per_kwh", Type::Float, float())
            .field("min_feed_in_tariff_euro_per_kwh", Type::Float, float())
            .field("max_feed_in_tariff_euro_per_kwh", Type::Float, float())
            .field("negative_import_price_slots", Type::Int, int())
            .field("positive_battery_export_slots", Type::Int, int())
    })
}

/// `TerminalValueCurveReport`.
#[must_use]
pub fn terminal_value_curve_report() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let floats = || Type::list(Type::Float);
        model("TerminalValueCurveReport")
            .field("energy_wh", floats(), Field::required())
            .field("value_euro", floats(), Field::required())
            .field("operating_value_euro", floats(), Field::required())
            .field("continuation_value_euro", floats(), Field::required())
            .field("marginal_euro_per_kwh", floats(), Field::required())
            .field("residual_energy_wh", Type::Float, Field::required())
            .field("window_slots", Type::Int, Field::required())
    })
}

/// `TerminalValueReport`.
#[must_use]
pub fn terminal_value_report() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let curve = || Type::optional(Type::Model(terminal_value_curve_report().clone()));
        let (plan, plan_field) = list_of(Type::Model(tail_plan_slot().clone()));
        model("TerminalValueReport")
            .field("control_horizon_hours", Type::Float, Field::required())
            .field("requested_tail_hours", Type::Float, Field::required())
            .field("effective_tail_hours", Type::Float, Field::required())
            .field("tail_end_hour", Type::Float, Field::required())
            .field("continuation_mode", Type::Str, Field::required())
            .field("mode", Type::Str, Field::required())
            .field("battery_energy_wh", Type::Float, Field::required())
            .field("credited_euro", Type::Float, Field::required())
            .field(
                "tail_operating_euro",
                Type::Float,
                Field::default(Value::Float(0.0)),
            )
            .field(
                "continuation_value_euro",
                Type::Float,
                Field::default(Value::Float(0.0)),
            )
            .field("curve", curve(), Field::default(Value::None))
            .field("continuation_curve", curve(), Field::default(Value::None))
            .field(
                "tail_diagnostics",
                Type::optional(Type::Model(tail_diagnostics().clone())),
                Field::default(Value::None),
            )
            .field("tail_plan", plan, plan_field)
            .field("reason", Type::Str, Field::default(Value::from("")))
    })
}

/// `Ohmrakel42Solution`: the native solution with the plan and its figures.
#[must_use]
pub fn ohmrakel42_solution() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    build(&CLASS, || {
        let ids = || list_of(Type::Str);
        let (battery_ids, battery_field) = ids();
        let (vehicle_ids, vehicle_field) = ids();
        let (appliance_ids, appliance_field) = ids();
        let (thermal_ids, thermal_field) = ids();
        let (limits, limits_field) = dict_of(Type::Model(storage_control_limits().clone()));
        let (controls, controls_field) = dict_of(Type::list(Type::Float));
        let (objective, objective_field) = dict_of(Type::Float);
        let (statistics, statistics_field) = dict_of(Type::Any);
        let (warnings, warnings_field) = list_of(Type::Model(planning_warning().clone()));
        model("Ohmrakel42Solution")
            .config(Config {
                extra: Extra::Forbid,
                ..pydantic_base_config()
            })
            .field(
                "algorithm",
                Type::Literal(vec![Value::from("OHMRAKEL42")]),
                Field::default(Value::from("OHMRAKEL42")),
            )
            .field("id", Type::Str, Field::required())
            .field(
                "generated_at",
                eos_pydantic_time::pendulum_datetime(),
                Field::required(),
            )
            .field(
                "start_datetime",
                eos_pydantic_time::pendulum_datetime(),
                Field::required(),
            )
            .field(
                "observation_datetime",
                eos_pydantic_time::pendulum_datetime(),
                Field::required(),
            )
            .field("interval_seconds", Type::Int, Field::required())
            .field("first_slot_fraction", Type::Float, Field::required())
            .field("battery_ids", battery_ids, battery_field)
            .field("vehicle_ids", vehicle_ids, vehicle_field)
            .field("appliance_ids", appliance_ids, appliance_field)
            .field("thermal_ids", thermal_ids, thermal_field)
            .field(
                "energy_management_plan_id",
                Type::optional(Type::Str),
                Field::default(Value::None),
            )
            .field(
                "optimization_solution_id",
                Type::optional(Type::Str),
                Field::default(Value::None),
            )
            .field("storage_limits", limits, limits_field)
            .field("controls", controls, controls_field)
            .field("objective", objective, objective_field)
            .field(
                "start_objective_eur",
                Type::Float,
                Field::default(Value::Float(0.0)),
            )
            .field("statistics", statistics, statistics_field)
            .field(
                "terminal_value",
                Type::optional(Type::Model(terminal_value_report().clone())),
                Field::default(Value::None),
            )
            .field(
                "warm_started",
                Type::Bool,
                Field::default(Value::Bool(false)),
            )
            .field("warnings", warnings, warnings_field)
    })
}

/// A dict of string keys, in order.
#[must_use]
pub fn dict(entries: Vec<(String, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(entries))
}

/// A list of floats.
#[must_use]
pub fn floats(values: &[f64]) -> Value {
    Value::List(values.iter().map(|&value| Value::Float(value)).collect())
}

/// A list of strings.
#[must_use]
pub fn strings(values: &[String]) -> Value {
    Value::List(
        values
            .iter()
            .map(|value| Value::from(value.as_str()))
            .collect(),
    )
}

/// `Model(**kwargs)`.
///
/// # Errors
///
/// The `ValidationError` of the model, as an error of its class.
pub fn instantiate(class: &Arc<ModelClass>, kwargs: Vec<(&str, Value)>) -> Result<Value> {
    let kwargs = dict(
        kwargs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    );
    Ok(eos_pydantic::model::model_validate(class, &kwargs, None)?)
}

/// The `PlanningWarning` model of a warning.
///
/// # Errors
///
/// Those of [`instantiate`].
pub fn warning_value(warning: &PlanningWarning) -> Result<Value> {
    instantiate(
        planning_warning(),
        vec![
            ("code", Value::from(warning.code.as_str())),
            ("message", Value::from(warning.message.as_str())),
            ("devices", strings(&warning.devices)),
        ],
    )
}

/// `int()` of a float of the reference (it truncates toward zero; NaN and infinity fail).
fn integral(value: f64) -> Result<Value> {
    num_bigint::BigInt::from_f64(value)
        .map(|big| Value::from(Int::from_big(big)))
        .ok_or_else(|| Error::undefined(format!("int() of {value}")))
}

/// The `TailPlanSlot` model of a slot of the tail plan.
///
/// # Errors
///
/// Those of [`instantiate`].
pub fn tail_plan_slot_value(slot: &TailPlanSlot) -> Result<Value> {
    instantiate(
        tail_plan_slot(),
        vec![
            ("slot", Value::from(slot.slot)),
            ("hour_from_start", Value::Float(slot.hour_from_start)),
            ("action", Value::from(slot.action.as_str())),
            (
                "alternative_action",
                Value::from(slot.alternative_action.as_str()),
            ),
            (
                "decision_margin_euro",
                Value::Float(slot.decision_margin_euro),
            ),
            (
                "soc_start_percentage",
                Value::Float(slot.soc_start_percentage),
            ),
            ("soc_end_percentage", Value::Float(slot.soc_end_percentage)),
            ("pv_wh", Value::Float(slot.pv_wh)),
            ("load_wh", Value::Float(slot.load_wh)),
            ("grid_import_wh", Value::Float(slot.grid_import_wh)),
            ("grid_export_wh", Value::Float(slot.grid_export_wh)),
            ("battery_charge_wh", Value::Float(slot.battery_charge_wh)),
            (
                "battery_discharge_wh",
                Value::Float(slot.battery_discharge_wh),
            ),
            (
                "import_price_euro_per_kwh",
                Value::Float(slot.import_price_euro_per_kwh),
            ),
            (
                "feed_in_tariff_euro_per_kwh",
                Value::Float(slot.feed_in_tariff_euro_per_kwh),
            ),
            ("slot_value_euro", Value::Float(slot.slot_value_euro)),
            (
                "remaining_value_euro",
                Value::Float(slot.remaining_value_euro),
            ),
            ("ac_charge_factor", Value::Float(slot.ac_charge_factor)),
            ("dc_charge_allowed", integral(slot.dc_charge_allowed)?),
            ("discharge_allowed", integral(slot.discharge_allowed)?),
            (
                "battery_grid_export_factor",
                Value::Float(slot.battery_grid_export_factor),
            ),
        ],
    )
}

/// The `TailDiagnostics` model of the diagnostics of a tail.
///
/// # Errors
///
/// Those of [`instantiate`].
pub fn tail_diagnostics_value(diagnostics: &TailDiagnostics) -> Result<Value> {
    instantiate(
        tail_diagnostics(),
        vec![
            ("slots", Value::from(diagnostics.slots)),
            ("slot_hours", Value::Float(diagnostics.slot_hours)),
            ("soc_grid_points", Value::from(diagnostics.soc_grid_points)),
            (
                "min_import_price_euro_per_kwh",
                Value::Float(diagnostics.min_import_price_euro_per_kwh),
            ),
            (
                "max_import_price_euro_per_kwh",
                Value::Float(diagnostics.max_import_price_euro_per_kwh),
            ),
            (
                "min_feed_in_tariff_euro_per_kwh",
                Value::Float(diagnostics.min_feed_in_tariff_euro_per_kwh),
            ),
            (
                "max_feed_in_tariff_euro_per_kwh",
                Value::Float(diagnostics.max_feed_in_tariff_euro_per_kwh),
            ),
            (
                "negative_import_price_slots",
                Value::from(diagnostics.negative_import_price_slots),
            ),
            (
                "positive_battery_export_slots",
                Value::from(diagnostics.positive_battery_export_slots),
            ),
        ],
    )
}
