//! `akkudoktoreos/prediction/presence.py`: the presence settings models.

use std::sync::Arc;

use eos_coremodel::pydantic::pydantic_base_config;
use eos_pydantic::schema::{
    Config, Extra, Field, ModelBuilder, ModelClass, ModelValidatorFn, Type,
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
// DATE FIELDS WAITING: ignore_windows: list[tuple[str, str]] = Field(default_factory=list,
// examples=[[["01:00", "03:00"]]], description="Daily local-time windows (start, end) whose
// detections do not count as presence, ...") with its after validator `_valid_windows`,
// which parses each text with `Time.fromisoformat` (`datetime.time.fromisoformat`, not
// public in `eos-time`) and refuses a time with an offset.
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
    .build()
}

/// `presence.py:PresenceAbsence` (`extra="forbid", frozen=True`).
// DATE FIELDS WAITING: start: datetime = Field(examples=["2026-12-24T08:00:00+01:00"]),
// end: datetime | None = Field(default=None, examples=["2026-12-28T18:00:00+01:00"]), and
// the after validator `validate_period` (both bounds aware or both naive, end after start
// in UTC). Without the required `start` no input validates as in the reference
// (`DATE_MODELS_WAITING`). `resolve(timezone_name)` is no settings behaviour.
#[must_use]
pub fn presence_absence() -> Arc<ModelClass> {
    forbid_extra(
        settings_base_model(
            "PresenceAbsence",
            "akkudoktoreos.prediction.presence",
            "A reported absence (away from ... until ...); it beats the learned pattern.\n\n``start``/``end`` are ISO date-times. A value with an offset (\"+01:00\", \"Z\") is exact; one\nwithout is read in the installation's time zone. ``end=None`` means \"until revoked\": the\nplan then assumes absence for its whole horizon. Revoke or shorten a running absence by\nsetting ``end`` to the return time and keep the entry: reported absences are also\nexcluded from learning for as long as they lie inside the history window.\n``zone_ids`` limits the entry to some presence areas (empty = all areas).",
        ),
        true,
    )
    .field(
        "zone_ids",
        Type::list(Type::Str),
        Field::factory("list", || Value::List(Vec::new())).max_length(16),
    )
    .field(
        "label",
        Type::optional(Type::Str),
        Field::default(Value::None).max_length(80).examples(vec![Value::from("Holiday")]),
    )
    .build()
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
            .le(3600_i64),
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
