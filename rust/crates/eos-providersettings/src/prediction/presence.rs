//! `akkudoktoreos/prediction/presence.py`: the presence settings models.

use std::sync::Arc;

use eos_coremodel::pydantic::pydantic_base_config;
use eos_pydantic::schema::{
    Config, Extra, Field, FieldValidatorFn, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, Value};
use eos_time::pystr;

use crate::base::settings_base_model;

/// `model_config = ConfigDict(extra="forbid", frozen=...)` merged into the configuration
/// of `PydanticBaseModel`.
fn forbid_extra(builder: ModelBuilder, frozen: bool) -> ModelBuilder {
    builder.config(Config {
        extra: Extra::Forbid,
        frozen,
        ..pydantic_base_config()
    })
}

/// `presence.py:PresenceZoneSettings` (`extra="forbid"`).
#[must_use]
pub fn presence_zone_settings() -> Arc<ModelClass> {
    forbid_extra(
        settings_base_model(
            "PresenceZoneSettings",
            "akkudoktoreos.prediction.presence",
            "Bind any occupancy area to an existing typed EOS presence measurement.",
        ),
        false,
    )
    .field(
        "measurement_key",
        Type::Str,
        Field::required().min_length(1),
    )
    .field(
        "ignore_windows",
        Type::list(Type::Tuple(vec![Type::Str, Type::Str])),
        Field::factory("list", || Value::List(Vec::new()))
            .examples(vec![Value::List(vec![Value::List(vec![
                Value::from("01:00"),
                Value::from("03:00"),
            ])])])
            .description(
                "Daily local-time windows (start, end) whose \
                detections do not count as presence, for \
                example a robot vacuum that runs every night. Coverage is unchanged.",
            ),
    )
    .field_validator(
        &["ignore_windows"],
        "_valid_windows",
        FieldValidatorFn::After(Arc::new(|value, _| validate_windows(value))),
    )
    .build()
}

fn validate_windows(value: &Value) -> Result<Value, FnError> {
    if let Value::List(windows) = value {
        for pair in windows {
            if let Value::Tuple(times) = pair {
                for text in times.iter().filter_map(Value::as_str_like) {
                    validate_local_time(text)?;
                }
            }
        }
    }
    Ok(value.clone())
}

/// `presence.py:PresenceAbsence` (`extra="forbid", frozen=True`).
#[must_use]
pub fn presence_absence() -> Arc<ModelClass> {
    const DOC: &str = "A reported absence (away from ... until ...); it beats the learned pattern.\n\
        \n\
        ``start``/``end`` are ISO date-times. A value with an offset (\"+01:00\", \"Z\") is exact; one\n\
        without is read in the installation's time zone. ``end=None`` means \"until revoked\": the\n\
        plan then assumes absence for its whole horizon. Revoke or shorten a running absence by\n\
        setting ``end`` to the return time and keep the entry: reported absences are also\n\
        excluded from learning for as long as they lie inside the history window.\n\
        ``zone_ids`` limits the entry to some presence areas (empty = all areas).";
    forbid_extra(
        settings_base_model("PresenceAbsence", "akkudoktoreos.prediction.presence", DOC),
        true,
    )
    .field(
        "start",
        eos_pydantic_time::datetime(),
        Field::required().examples(vec![Value::from("2026-12-24T08:00:00+01:00")]),
    )
    .field(
        "end",
        Type::optional(eos_pydantic_time::datetime()),
        Field::default(Value::None).examples(vec![Value::from("2026-12-28T18:00:00+01:00")]),
    )
    .field(
        "zone_ids",
        Type::list(Type::Str),
        Field::factory("list", || Value::List(Vec::new())).max_length(16),
    )
    .field(
        "label",
        Type::optional(Type::Str),
        Field::default(Value::None)
            .max_length(80)
            .examples(vec![Value::from("Holiday")]),
    )
    .model_validator(
        "validate_period",
        ModelValidatorFn::After(Arc::new(|value, _| validate_period(value))),
    )
    .build()
}

fn validate_period(value: &Value) -> Result<Value, FnError> {
    use eos_pydantic_time::objects::as_datetime;
    use eos_pydantic_time::value::fn_error;
    use eos_time::datetime::convert;
    let utc = eos_time::tz::utc();
    if let Value::Model(model) = value
        && let Some(start) = model.get("start").and_then(as_datetime)
        && let Some(end) = model.get("end").and_then(as_datetime)
    {
        if start.tz.is_none() != end.tz.is_none() {
            return Err(FnError::Value(
                "Absence start and end must both carry an offset or both not".into(),
            ));
        }
        let start = convert(&utc, start, false).map_err(|e| fn_error(&e))?;
        let end = convert(&utc, end, false).map_err(|e| fn_error(&e))?;
        if !end.py_cmp(&start).map_err(|e| fn_error(&e))?.is_gt() {
            return Err(FnError::Value("Absence end must be after its start".into()));
        }
    }
    Ok(value.clone())
}

/// `presence.py:PresenceCommonSettings` (`extra="forbid"`).
#[must_use]
pub fn presence_common_settings(
    zone: &Arc<ModelClass>,
    absence: &Arc<ModelClass>,
) -> Arc<ModelClass> {
    forbid_extra(
        settings_base_model(
            "PresenceCommonSettings",
            "akkudoktoreos.prediction.presence",
            "Optional history provider; no fixed occupancy or comfort calendar.",
        ),
        false,
    )
    .field(
        "provider",
        Type::optional(Type::Literal(vec![Value::from("PresenceHistory")])),
        Field::default(Value::None).examples(vec![Value::None]),
    )
    .field(
        "zones",
        Type::dict(Type::Str, Type::Model(Arc::clone(zone))),
        Field::factory("dict", || Value::Dict(Dict::new())),
    )
    .field(
        "history_days",
        Type::Int,
        Field::default(Value::from(56_i64))
            .strict(true)
            .ge(7_i64)
            .le(89_i64),
    )
    .field(
        "minimum_support_days",
        Type::Int,
        Field::default(Value::from(7_i64))
            .strict(true)
            .ge(1_i64)
            .le(89_i64)
            .description(
                "Minimum history for comfort reduction; provisional probabilities appear \
            earlier.",
            ),
    )
    .field(
        "allow_provisional_setback",
        Type::Bool,
        Field::default(Value::Bool(false)),
    )
    .field(
        "sample_max_age_seconds",
        Type::Int,
        Field::default(Value::from(90_i64))
            .strict(true)
            .gt(0_i64)
            .le(3600_i64)
            .description(
                "Maximum age of a presence reading [s]. A reading also counts this long in the \
                history, and a longer gap interrupts an absence. An adapter reads once per energy \
                management run (ems.interval): with the default EOS then recognizes no absence. \
                To lower the heating during an absence, set it and \
                thermal.presence_max_age_seconds to more than the time between two readings, \
                with a sensor that stays on for longer than that.",
            ),
    )
    .field(
        "occupancy_hold_seconds",
        Type::Int,
        Field::default(Value::from(600_i64))
            .strict(true)
            .ge(0_i64)
            .le(3600_i64)
            .description(
                "A detection counts as presence for this long (a radar reports flashes of \
            seconds); 0 holds it only until the next sample.",
            ),
    )
    .field(
        "absence_delay_seconds",
        Type::Int,
        Field::default(Value::from(1800_i64)).strict(true).gt(0_i64),
    )
    .field(
        "local_correction_seconds",
        Type::Int,
        Field::default(Value::from(3600_i64))
            .strict(true)
            .ge(900_i64)
            .le(14400_i64),
    )
    .field(
        "recency_half_life_days",
        Type::Float,
        Field::default(Value::from(21_i64))
            .gt(0_i64)
            .allow_inf_nan(false),
    )
    .field(
        "minimum_bucket_coverage",
        Type::Float,
        Field::default(Value::Float(0.8))
            .gt(0_i64)
            .le(1_i64)
            .allow_inf_nan(false),
    )
    .field(
        "absence_probability_threshold",
        Type::Float,
        Field::default(Value::Float(0.2))
            .gt(0_i64)
            .lt(0.5)
            .allow_inf_nan(false),
    )
    .field(
        "absences",
        Type::list(Type::Model(Arc::clone(absence))),
        Field::factory("list", || Value::List(Vec::new()))
            .max_length(32)
            .description("Reported absences (from/until); they beat the learned presence pattern."),
    )
    .field(
        "absence_return_hold_minutes",
        Type::Int,
        Field::default(Value::from(120_i64))
            .strict(true)
            .ge(0_i64)
            .le(720_i64)
            .description("After a reported absence ends, comfort is required for this long."),
    )
    .model_validator(
        "validate_bindings",
        ModelValidatorFn::After(Arc::new(|instance, _| {
            validate_bindings(instance)?;
            Ok(instance.clone())
        })),
    )
    .build()
}

/// `re.fullmatch(r"[A-Za-z0-9][A-Za-z0-9_-]*", key)`: ASCII letters and digits only.
fn valid_area_id(key: &str) -> bool {
    let mut chars = key.chars();
    chars.next().is_some_and(|c| c.is_ascii_alphanumeric())
        && chars.all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
}

/// `validate_bindings`: area ids by the pattern, measurement keys without surrounding
/// white space (`str.strip()`, also `\x1c` to `\x1f`), and a provider only with zones.
fn validate_bindings(instance: &Value) -> Result<(), FnError> {
    let Value::Model(settings) = instance else {
        return Ok(());
    };
    let zones = match settings.get("zones") {
        Some(Value::Dict(zones)) => zones.iter().collect::<Vec<_>>(),
        _ => Vec::new(),
    };
    if zones
        .iter()
        .any(|(key, _)| !matches!(key, Value::Str(key) if valid_area_id(key)))
    {
        return Err(FnError::Value(
            "Presence area IDs require letters, digits, underscores or hyphens".into(),
        ));
    }
    let padded = |zone: &Value| match zone {
        Value::Model(zone) => matches!(
            zone.get("measurement_key"),
            Some(Value::Str(key)) if pystr::strip(key) != key
        ),
        _ => false,
    };
    if zones.iter().any(|(_, zone)| padded(zone)) {
        return Err(FnError::Value(
            "Presence measurement keys must not contain surrounding whitespace".into(),
        ));
    }
    let provider = !matches!(settings.get("provider"), None | Some(Value::None));
    if provider && zones.is_empty() {
        return Err(FnError::Value(
            "An enabled presence provider requires measurement bindings".into(),
        ));
    }
    Ok(())
}

/// Reuse the ISO clock parser through datetime.fromisoformat, as in presencehistory.
fn validate_local_time(text: &str) -> Result<(), FnError> {
    let body = text.strip_prefix('T').unwrap_or(text);
    let time = eos_time::isoformat::datetime_fromisoformat(&format!("2000-01-01T{body}")).map_err(
        |e| {
            if e.message.starts_with("Invalid isoformat string") {
                FnError::Value(format!("Invalid isoformat string: {}", pystr::repr(text)))
            } else {
                eos_pydantic_time::value::fn_error(&e)
            }
        },
    )?;
    if time.tz.is_some() {
        return Err(FnError::Value(
            "Presence ignore windows require local clock times without offsets.".into(),
        ));
    }
    Ok(())
}
