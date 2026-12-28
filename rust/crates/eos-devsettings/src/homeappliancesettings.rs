//! `devices/settings/homeappliancesettings.py`: the settings of a controllable home
//! appliance, a shiftable load.

use std::sync::Arc;

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{Dict, ModelInstance, PyErrorValue, Value};

use crate::common::{field, model_after, model_before, str_dict, value_error, x_scope};
use crate::devicebasesettings::devices_base_settings_builder;
use crate::devicesabc::{
    consumer_deadline_policy, consumer_schedule_mode, validate_home_appliance_load_definition,
};

/// `json_schema_extra` that starts with `x-scope`.
fn extra_scoped(pairs: Vec<(&str, Value)>) -> Value {
    let mut all = vec![("x-scope", x_scope())];
    all.extend(pairs);
    str_dict(all)
}

/// `_profile_replaces_flat_defaults` (model validator, mode `before`): with an explicit
/// profile, `consumption_wh` and `duration_h` default to `None`.
fn profile_replaces_flat_defaults(value: &Value) -> Value {
    let Value::Dict(dict) = value else {
        return value.clone();
    };
    if matches!(
        dict.get_str("load_profile_power_w"),
        None | Some(Value::None)
    ) {
        return value.clone();
    }
    let mut copy: Dict = dict.clone();
    for name in ["consumption_wh", "duration_h"] {
        if copy.get_str(name).is_none() {
            copy.insert(Value::from(name), Value::None);
        }
    }
    Value::Dict(copy)
}

/// Count the distinct cycle indices if a schedule was supplied.
#[must_use]
pub fn effective_num_cycles(model: &ModelInstance) -> Value {
    try_effective_num_cycles(model).unwrap_or(Value::None)
}

/// Evaluate the property with the cycle conversion errors of the sequence.
///
/// # Errors
///
/// Returns the sequence's error when a cycle index cannot be converted to an integer.
pub fn try_effective_num_cycles(model: &ModelInstance) -> Result<Value, PyErrorValue> {
    if let Value::Model(sequence) = field(model, "cycle_time_windows") {
        let windows = eos_timewindow_model::configabc::SequenceFields::of(sequence)?;
        return Ok(Value::from(windows.num_cycles()? as i64));
    }
    Ok(field(model, "num_cycles").clone())
}

/// `measurement_keys`: the keys of the completed cycles and of the start of the run in
/// progress, `{device_id}.cycles_completed` and `{device_id}.run_started_at` by default.
#[must_use]
pub fn measurement_keys(model: &ModelInstance) -> Vec<String> {
    let device_id = field(model, "device_id").str();
    let key = |name: &str, default: &str| match field(model, name).as_str_like() {
        Some(key) if !key.is_empty() => key.to_owned(),
        _ => format!("{device_id}.{default}"),
    };
    vec![
        key("cycles_completed_measurement_key", "cycles_completed"),
        key("run_started_measurement_key", "run_started_at"),
    ]
}

/// `homeappliancesettings.py:HomeApplianceCommonSettings`.
#[must_use]
pub fn home_appliance_common_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_home_appliance_common_settings))
}

/// Declares the class of [`home_appliance_common_settings`], once per process.
fn build_home_appliance_common_settings() -> Arc<ModelClass> {
    let schedule_mode = consumer_schedule_mode();
    let deadline_policy = consumer_deadline_policy();
    devices_base_settings_builder("HomeApplianceCommonSettings")
        .field("consumption_wh", Type::optional(Type::Int), Field::default(Value::from(3000)).gt(0).json_schema_extra(str_dict(vec![("description", Value::from("Energy consumption per run cycle [Wh].")), ("examples", Value::List(vec![Value::from(2000)])), ("x-scope", x_scope())])))
        .field("duration_h", Type::optional(Type::Int), Field::default(Value::from(3)).gt(0).le(24).json_schema_extra(str_dict(vec![("description", Value::from("Run duration per cycle [h] (1-24).")), ("examples", Value::List(vec![Value::from(2)])), ("x-scope", x_scope())])))
        .field("num_cycles", Type::Int, Field::default(Value::from(1)).ge(1).json_schema_extra(str_dict(vec![("description", Value::from("Number of times the appliance must run within the horizon. Required when cycle_time_windows is null (unconstrained). Ignored when cycle_time_windows is provided -- the number of distinct cycle indices in the windows defines num_cycles. Defaults to 1.")), ("examples", Value::List(vec![Value::from(1), Value::from(2)])), ("x-scope", x_scope())])))
        .field("cycle_time_windows", Type::optional(Type::Model(Arc::clone(&eos_timewindow_model::configabc::models().cycle_time_window_sequence))), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("Per-cycle allowed scheduling time windows. Each window's value field specifies the cycle index (0-based). When null, the appliance may start at any step and num_cycles must be set explicitly.")), ("examples", Value::List(vec![Value::None, str_dict(vec![("windows", Value::List(vec![str_dict(vec![("start_time", Value::from("07:00")), ("duration", Value::from("5 hours")), ("value", Value::from(0))]), str_dict(vec![("start_time", Value::from("17:00")), ("duration", Value::from("5 hours")), ("value", Value::from(1))])]))])])), ("x-scope", Value::List(vec![Value::from("OHMRAKEL42")]))])))
        .field("min_cycle_gap_h", Type::Int, Field::default(Value::from(0)).ge(0).json_schema_extra(str_dict(vec![("description", Value::from("Minimum idle time between the end of one cycle and the start of the next [h]. Applies uniformly between all consecutive cycles. 0 means back-to-back runs are permitted.")), ("examples", Value::List(vec![Value::from(0), Value::from(1), Value::from(4)])), ("x-scope", x_scope())])))
        .field("cycles_completed_measurement_key", Type::optional(Type::Str), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("Measurement store key holding the number of cycles already completed in the current planning day. Read at the start of a planning. Defaults to '{device_id}.cycles_completed' when null.")), ("examples", Value::List(vec![Value::from("dishwasher.cycles_completed"), Value::None])), ("x-scope", x_scope())])))
        .field("run_started_measurement_key", Type::optional(Type::Str), Field::default(Value::None).json_schema_extra(str_dict(vec![("description", Value::from("Measurement store key holding the start of the run in progress as UNIX time in seconds, 0 when no run is in progress. The executor sets it when it switches the appliance on for a planned run and sets 0 when the device reports the run as finished (then it also increments the completed cycles). The OHMRAKEL42 optimizer keeps a run in progress until then. Defaults to '{device_id}.run_started_at' when null.")), ("examples", Value::List(vec![Value::from("dishwasher.run_started_at"), Value::None])), ("x-scope", x_scope())])))
        .field("load_profile_power_w", Type::optional(Type::list(Type::Float)), Field::default(Value::None).json_schema_extra(extra_scoped(vec![("description", Value::from("Explicit load profile describing a single complete run as a sequence of non-negative power values in watts. Each value covers 'load_profile_interval_seconds'. Mutually exclusive with consumption_wh/duration_h.")), ("examples", Value::List(vec![Value::List(vec![Value::Float(200.0), Value::Float(2000.0), Value::Float(1800.0), Value::Float(100.0)])]))])))
        .field("load_profile_interval_seconds", Type::optional(Type::Int), Field::default(Value::None).gt(0).json_schema_extra(extra_scoped(vec![("description", Value::from("Duration of one 'load_profile_power_w' step in seconds. Defaults to the configured optimization interval when a profile is given.")), ("examples", Value::List(vec![Value::from(900), Value::from(3600)]))])))
        .field("schedule_mode", Type::Enum(Arc::clone(&schedule_mode)), Field::default(schedule_mode.member("ONCE")).json_schema_extra(extra_scoped(vec![("description", Value::from("Scheduling mode: ONCE (a single run within the horizon) or DAILY (one run per local calendar day with a feasible full run).")), ("examples", Value::List(vec![Value::from("ONCE"), Value::from("DAILY")]))])))
        .field("time_windows", Type::optional(Type::Model(Arc::clone(&eos_timewindow_model::configabc::models().time_window_sequence))), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("List of allowed time windows. Defaults to optimization general time window.")), ("examples", Value::List(vec![Value::List(vec![str_dict(vec![("start_time", Value::from("10:00")), ("duration", Value::from("3 hours"))])])]))])))
        .field("earliest_start_datetime", Type::optional(eos_pydantic_time::pendulum_datetime()), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Absolute earliest moment the run may start. Starts before it are dropped, in addition to 'time_windows' and the horizon. A date time without timezone is read as local time of the configured location ('general.timezone'). This bound is never relaxed.")), ("examples", Value::List(vec![Value::None, Value::from("2026-07-15T20:00:00+02:00")]))])))
        .field("deadline_datetime", Type::optional(eos_pydantic_time::pendulum_datetime()), Field::default(Value::None).json_schema_extra(str_dict(vec![("x-scope", Value::List(vec![Value::from("OHMRAKEL42")])), ("description", Value::from("Absolute deadline: the complete run must have *finished* at or before this moment (e.g. end of the day, or 03:00 tonight). A date time without timezone is read as local time of the configured location ('general.timezone'). See 'deadline_policy' for what happens when no start can meet it.")), ("examples", Value::List(vec![Value::None, Value::from("2026-07-16T03:00:00+02:00")]))])))
        .field("deadline_policy", Type::Enum(Arc::clone(&deadline_policy)), Field::default(deadline_policy.member("BEST_EFFORT")).json_schema_extra(extra_scoped(vec![("description", Value::from("What to do when 'deadline_datetime' cannot be met: BEST_EFFORT runs as early as possible instead (warning logged), STRICT keeps the deadline (an appliance that cannot meet it is left out of the plan or planned without a run, with a warning).")), ("examples", Value::List(vec![Value::from("BEST_EFFORT"), Value::from("STRICT")]))])))
        .model_validator(
            "_profile_replaces_flat_defaults",
            model_before(|value| Ok(profile_replaces_flat_defaults(value))),
        )
        .field_validator(&["earliest_start_datetime","deadline_datetime"], "transform_to_datetime", crate::common::before(crate::sitetime::to_site_datetime))
        .model_validator(
            "validate_load_definition",
            model_after(|model| {
                validate_home_appliance_load_definition(
                    field(model, "load_profile_power_w"),
                    field(model, "load_profile_interval_seconds"),
                    field(model, "consumption_wh"),
                    field(model, "duration_h"),
                )
                // The validated fields leave only the ValueErrors.
                .map_err(|error| value_error(error.message))
            }),
        )
        .model_validator("validate_schedule_bounds",model_after(|model| {
            use eos_pydantic_time::objects::as_datetime;
            use eos_time::datetimeutil::{compare_datetimes,Input};
            let start = field(model,"earliest_start_datetime");
            let deadline = field(model,"deadline_datetime");
            if let (Some(a),Some(b)) = (as_datetime(start),as_datetime(deadline))
                && compare_datetimes(b,a,&Input::None).map_err(|e| eos_pydantic_time::value::fn_error(&e))?.le() {
                return Err(value_error(format!("deadline_datetime {} must be after earliest_start_datetime {}.",deadline.str(),start.str())));
            }
            Ok(())
        }))
        .model_validator(
            "_validate_num_cycles_specified",
            model_after(|model| {
                if matches!(field(model,"cycle_time_windows"),Value::None) && matches!(field(model, "num_cycles"), Value::None) {
                    return Err(value_error(
                        "num_cycles must be set when cycle_time_windows is null. Provide \
                         either cycle_time_windows (windows define cycle count) or set \
                         num_cycles explicitly.",
                    ));
                }
                Ok(())
            }),
        )
        .try_computed_field(
            "effective_num_cycles",
            Type::Int,
            Some(
                "Number of cycles as seen by the optimizer.\n\nDerived from \
                 cycle_time_windows.num_cycles() when windows are\nprovided; falls back to \
                 the explicit num_cycles field otherwise.",
            ),
            try_effective_num_cycles,
        )
        .computed_field(
            "measurement_keys",
            Type::optional(Type::list(Type::Str)),
            Some("Measurement keys for the home appliance stati that are measurements."),
            |model| {
                Value::List(
                    measurement_keys(model)
                        .into_iter()
                        .map(Value::from)
                        .collect(),
                )
            },
        )
        .build()
}
