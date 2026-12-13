//! `thermal/thermaltracking.py`: the explicit, bounded room-target tracking pilot, without
//! device communication. The six models and `ThermalTrackingPolicy`, whose admission state
//! lives between calls; the clock is the `now` of each call.
//!
//! `propose` reads the instances as the reference reads attributes (`crate::pyops`), so an
//! instance that `model_construct` filled with other values behaves as in the reference, and
//! it changes the state in the reference's order, also where it then raises.

use std::sync::{Arc, OnceLock};

use eos_pydantic::model::{Error as ModelError, model_validate};
use eos_pydantic::schema::{Field, Meta, ModelBuilder, ModelClass, Type};
use eos_pydantic::serialize::{DumpOptions, model_dump_json};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{CompareOp, Dict, PyErrorValue, Value};
use eos_pydantic_time::objects::{as_datetime, from_datetime};
use eos_time::datetime::{DateTime, convert};
use eos_time::tz;
use sha2::{Digest, Sha256};

use crate::error::{Error, Result};
use crate::fields::{build, get, thermal_config, unexpected};
use crate::presence::{no_tzinfo, presence_correction};
use crate::pyops::{
    add, add_seconds_value, attribute, compare, equals, py_max, py_min, sub, tp_name, truth,
};
use crate::thermalabsences::instant;
use crate::thermalmodels::{
    finite_number, model_after, nonempty_text, nonnegative_revision, thermal_model, thermal_plan,
    utc_datetime,
};

/// `StrictBool`.
fn strict_bool() -> Type {
    Type::annotated(Type::Bool, vec![Meta::Strict(true)])
}

fn literal(values: Vec<Value>) -> Type {
    Type::Literal(values)
}

fn text_literal(values: &[&str]) -> Type {
    literal(values.iter().map(|v| Value::from(*v)).collect())
}

/// `int = Field(default=..., strict=True, gt=0)`.
fn strict_positive_int(default: i64) -> Field {
    Field::default(default).strict(true).gt(0)
}

/// `ThermalTrackingSettings`: disabled-by-default limits for a separate room-target pilot.
#[must_use]
pub fn thermal_tracking_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalTrackingSettings")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("enabled", strict_bool(), Field::default(false))
            .field(
                "operation",
                text_literal(&["pilot", "continuous"]),
                Field::default("pilot"),
            )
            .field(
                "zone_id",
                Type::optional(nonempty_text()),
                Field::default(Value::None),
            )
            .field(
                "minimum_temperature_c",
                finite_number(),
                Field::default(18).ge(5).le(30),
            )
            .field(
                "occupied_tolerance_c",
                finite_number(),
                Field::default(0.3).ge(0).le(1),
            )
            .field(
                "max_increase_c",
                finite_number(),
                Field::default(0.5).ge(0).le(3.0),
            )
            .field(
                "maximum_preheat_temperature_c",
                finite_number(),
                Field::default(30.0).ge(5).le(30),
            )
            .field(
                "max_decrease_c",
                finite_number(),
                Field::default(0.5).ge(0).le(0.5),
            )
            .field(
                "cold_guard_below_manual_c",
                finite_number(),
                Field::default(0.25).ge(0).le(0.5),
            )
            .field(
                "measured_room_ceiling_above_manual_c",
                finite_number(),
                Field::default(0.5).gt(0).le(0.5),
            )
            .field("lease_seconds", Type::Int, strict_positive_int(150).le(300))
            .field(
                "operator_max_age_seconds",
                Type::Int,
                strict_positive_int(90),
            )
            .field("room_max_age_seconds", Type::Int, strict_positive_int(180))
            .field(
                "presence_max_age_seconds",
                Type::Int,
                strict_positive_int(90),
            )
            .field(
                "source_max_age_seconds",
                Type::Int,
                strict_positive_int(1800),
            )
            .field(
                "absence_delay_seconds",
                Type::Int,
                strict_positive_int(1800),
            )
            .model_validator(
                "require_enabled_zone",
                model_after(|model| {
                    let enabled = get(model, "enabled").ok_or_else(|| unexpected("enabled"))?;
                    if truth(enabled) && matches!(get(model, "zone_id"), Some(Value::None)) {
                        return Err(FnError::Value(
                            "An enabled tracking pilot requires an explicit zone_id".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `ThermalTrackingSettings.maximum_for_target(manual_target_c)`: `min(30.0,
/// max(manual, maximum_preheat_temperature_c), manual + max_increase_c)`.
///
/// # Errors
///
/// The `TypeError` of comparing or adding values of other types.
pub fn maximum_for_target(settings: &Value, manual_target_c: &Value) -> Result<Value> {
    let preheat = py_max(
        manual_target_c,
        &[attribute(settings, "maximum_preheat_temperature_c")?],
    )?;
    let increased = add(manual_target_c, attribute(settings, "max_increase_c")?)?;
    py_min(&Value::Float(30.0), &[&preheat, &increased])
}

/// `ThermalTrackingOperator`: the current manual baseline.
#[must_use]
pub fn thermal_tracking_operator() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalTrackingOperator")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field(
                "master_power",
                text_literal(&["On", "Off"]),
                Field::required(),
            )
            .field(
                "control_mode",
                text_literal(&["mpc", "quiet", "direct"]),
                Field::required(),
            )
            .field(
                "target_temperature_c",
                finite_number(),
                Field::required().ge(16).le(30),
            )
            .field(
                "control_revision",
                nonnegative_revision(),
                Field::required(),
            )
            .field("observed_at", utc_datetime(), Field::required())
            .build()
    })
}

/// `ThermalTrackingPresence`: the current presence health and comfort requirement.
#[must_use]
pub fn thermal_tracking_presence() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalTrackingPresence")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("valid", strict_bool(), Field::default(false))
            .field(
                "present",
                Type::optional(strict_bool()),
                Field::default(Value::None),
            )
            .field(
                "require_comfort",
                Type::optional(strict_bool()),
                Field::default(Value::None),
            )
            .field(
                "verified_at",
                Type::optional(utc_datetime()),
                Field::default(Value::None),
            )
            .field(
                "absent_since",
                Type::optional(utc_datetime()),
                Field::default(Value::None),
            )
            .build()
    })
}

/// `ThermalTrackingSource.preserve_plan_issue_time`.
fn preserve_plan_issue_time(model: &Value) -> std::result::Result<(), FnError> {
    let field = |name: &str| get(model, name).ok_or_else(|| unexpected(name));
    let plan = field("plan")?;
    let value_error = |e: Error| FnError::Value(e.to_string());
    if !matches!(plan, Value::None) {
        let plan_issued = get(plan, "issued_at").ok_or_else(|| unexpected("plan.issued_at"))?;
        if !equals(plan_issued, field("issued_at")?).map_err(value_error)? {
            return Err(FnError::Value(
                "Tracking source issued_at must preserve plan.issued_at".into(),
            ));
        }
    }
    let Value::Tuple(power) = field("electric_power_w")? else {
        return Err(unexpected("electric_power_w"));
    };
    if !power.is_empty() {
        let mismatch = match plan {
            Value::None => true,
            plan => match get(plan, "intervals") {
                Some(Value::Tuple(intervals) | Value::List(intervals)) => {
                    intervals.len() != power.len()
                }
                _ => return Err(unexpected("plan.intervals")),
            },
        };
        let mut negative = false;
        if !mismatch {
            for p in power {
                if compare(p, &Value::from(0), CompareOp::Lt).map_err(value_error)? {
                    negative = true;
                    break;
                }
            }
        }
        if mismatch || negative {
            return Err(FnError::Value(
                "Source power must be nonnegative and match every plan interval".into(),
            ));
        }
    }
    Ok(())
}

/// `ThermalTrackingSource`: the latest source attempt, including failures that revoke
/// previous plans.
#[must_use]
pub fn thermal_tracking_source() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalTrackingSource")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("status", nonempty_text(), Field::required())
            .field("issued_at", utc_datetime(), Field::required())
            .field(
                "plan",
                Type::optional(Type::Model(Arc::clone(thermal_plan()))),
                Field::default(Value::None),
            )
            .field(
                "physical_checks_passed",
                strict_bool(),
                Field::default(false),
            )
            .field("recovery_active", strict_bool(), Field::default(false))
            .field(
                "electric_power_w",
                Type::tuple_of(finite_number()),
                Field::default(Value::Tuple(Vec::new())),
            )
            .field(
                "shadow_only",
                literal(vec![Value::Bool(true)]),
                Field::default(true),
            )
            .field(
                "execution_allowed",
                literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .model_validator(
                "preserve_plan_issue_time",
                model_after(preserve_plan_issue_time),
            )
            .build()
    })
}

/// `ThermalTrackingPresence()`, the default of `ThermalTrackingRequest.presence`.
fn default_presence() -> std::result::Result<Value, PyErrorValue> {
    model_validate(thermal_tracking_presence(), &Value::Dict(Dict::new()), None).map_err(|error| {
        match error {
            ModelError::Raised(raised) => raised,
            ModelError::Validation(error) => PyErrorValue {
                class: "ValidationError".to_owned(),
                message: error.to_string(),
            },
        }
    })
}

/// `ThermalTrackingRequest`: the runtime inputs of one evaluation.
#[must_use]
pub fn thermal_tracking_request() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalTrackingRequest")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("zone_id", nonempty_text(), Field::required())
            .field(
                "operator",
                Type::Model(Arc::clone(thermal_tracking_operator())),
                Field::required(),
            )
            .field(
                "room_temperature_c",
                finite_number(),
                Field::required().ge(-40).le(85),
            )
            .field("room_observed_at", utc_datetime(), Field::required())
            .field(
                "presence",
                Type::Model(Arc::clone(thermal_tracking_presence())),
                Field::try_factory("ThermalTrackingPresence", default_presence),
            )
            .field(
                "source",
                Type::Model(Arc::clone(thermal_tracking_source())),
                Field::required(),
            )
            .field(
                "presence_correction",
                Type::optional(Type::Model(Arc::clone(presence_correction()))),
                Field::default(Value::None),
            )
            .field(
                "pilot_expires_at",
                Type::optional(utc_datetime()),
                Field::required(),
            )
            .build()
    })
}

/// `ThermalTrackingProposal`: a short-lived target-only permission.
#[must_use]
pub fn thermal_tracking_proposal() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let optional_utc = || Type::optional(utc_datetime());
        ModelBuilder::new("ThermalTrackingProposal")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("source", text_literal(&["eos"]), Field::default("eos"))
            .field(
                "scope",
                text_literal(&["room_target_only"]),
                Field::default("room_target_only"),
            )
            .field(
                "shadow_only",
                literal(vec![Value::Bool(true)]),
                Field::default(true),
            )
            .field(
                "execution_allowed",
                literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .field(
                "full_optimization_execution_allowed",
                literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .field(
                "battery_execution_allowed",
                literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .field(
                "native_tracking_validated",
                literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .field("pilot_tracking_allowed", strict_bool(), Field::required())
            .field(
                "proposal_kind",
                text_literal(&["tracking", "manual_fallback"]),
                Field::required(),
            )
            .field("proposal_id", nonempty_text(), Field::required())
            .field("zone_id", nonempty_text(), Field::required())
            .field(
                "plan_id",
                Type::optional(nonempty_text()),
                Field::default(Value::None),
            )
            .field(
                "plan_revision",
                Type::optional(nonnegative_revision()),
                Field::default(Value::None),
            )
            .field(
                "basis_control_revision",
                nonnegative_revision(),
                Field::required(),
            )
            .field("manual_target_c", finite_number(), Field::required())
            .field("target_temperature_c", finite_number(), Field::required())
            .field("min_temperature_c", finite_number(), Field::required())
            .field("max_temperature_c", finite_number(), Field::required())
            .field("issued_at", utc_datetime(), Field::required())
            .field("valid_until", optional_utc(), Field::default(Value::None))
            .field(
                "interval_start",
                optional_utc(),
                Field::default(Value::None),
            )
            .field("interval_end", optional_utc(), Field::default(Value::None))
            .field(
                "plan_issued_at",
                optional_utc(),
                Field::default(Value::None),
            )
            .field("require_comfort", strict_bool(), Field::required())
            .field(
                "absence_delay_satisfied",
                strict_bool(),
                Field::default(false),
            )
            .field(
                "quiet_max_fan",
                literal(vec![Value::from(2), Value::from(3)]),
                Field::required(),
            )
            .field("reason", nonempty_text(), Field::required())
            .field(
                "operation",
                text_literal(&["pilot", "continuous"]),
                Field::default("pilot"),
            )
            .field("heating_allowed", strict_bool(), Field::default(true))
            .field(
                "electric_power_w",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(0),
            )
            .build()
    })
}

/// The items of a tuple attribute (`plan.intervals`).
fn items<'a>(instance: &'a Value, name: &str) -> Result<&'a [Value]> {
    match attribute(instance, name)? {
        Value::Tuple(items) | Value::List(items) => Ok(items),
        other => Err(Error::Type(format!(
            "'{}' object is not iterable",
            other.type_name()
        ))),
    }
}

/// `_current_interval(plan, now)`: the first interval with `start <= now < end`, with its
/// position.
fn current_at(plan: &Value, now: &Value) -> Result<Option<(usize, Value)>> {
    for (index, band) in items(plan, "intervals")?.iter().enumerate() {
        if compare(attribute(band, "start_datetime")?, now, CompareOp::Le)?
            && compare(now, attribute(band, "end_datetime")?, CompareOp::Lt)?
        {
            return Ok(Some((index, band.clone())));
        }
    }
    Ok(None)
}

/// `_current_interval(plan, now)`: the first interval of `plan.intervals` with
/// `start_datetime <= now < end_datetime`, or `None`.
///
/// # Errors
///
/// The `TypeError` of comparing date-times of mixed awareness or other values.
pub fn current_interval(plan: &Value, now: &Value) -> Result<Option<Value>> {
    Ok(current_at(plan, now)?.map(|(_, band)| band))
}

/// `plan.intervals.index(band)` for the band at `position`: the first interval that is
/// the band (`position`) or equal to it, as `tuple.index` compares identity first.
fn index_of(plan: &Value, position: usize, band: &Value) -> Result<usize> {
    for (index, item) in items(plan, "intervals")?.iter().enumerate().take(position) {
        if equals(item, band)? {
            return Ok(index);
        }
    }
    Ok(position)
}

/// `power[index]` of the stored power.
fn subscript(power: &Value, index: usize) -> Result<Value> {
    let (items, kind) = match power {
        Value::Tuple(items) => (items, "tuple"),
        Value::List(items) => (items, "list"),
        other => {
            return Err(Error::Type(format!(
                "'{}' object is not subscriptable",
                other.type_name()
            )));
        }
    };
    items.get(index).cloned().ok_or_else(|| Error::Other {
        class: "IndexError",
        message: format!("{kind} index out of range"),
    })
}

/// `plan.intervals[0]`.
fn first_interval(plan: &Value) -> Result<&Value> {
    let kind = if matches!(attribute(plan, "intervals")?, Value::List(_)) {
        "list"
    } else {
        "tuple"
    };
    items(plan, "intervals")?
        .first()
        .ok_or_else(|| Error::Other {
            class: "IndexError",
            message: format!("{kind} index out of range"),
        })
}

/// `(a - b).total_seconds()` of two date-times.
fn seconds_between(a: &Value, b: &Value) -> Result<f64> {
    let (Some(x), Some(y)) = (as_datetime(a), as_datetime(b)) else {
        return Err(Error::Type(format!(
            "unsupported operand type(s) for -: '{}' and '{}'",
            tp_name(a),
            tp_name(b)
        )));
    };
    Ok(x.sub_dt(y)?.total_seconds())
}

/// `low <= value <= high` with Python's chained comparison.
fn between(low: &Value, value: &Value, high: &Value) -> Result<bool> {
    Ok(compare(low, value, CompareOp::Le)? && compare(value, high, CompareOp::Le)?)
}

/// `value is False` / `value is True`.
fn is_bool(value: &Value, flag: bool) -> bool {
    matches!(value, Value::Bool(v) if *v == flag)
}

/// The hex SHA-256 of a text.
fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes())
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}

/// `ThermalTrackingPolicy`: in-memory active/pending admission; no files, threads or
/// actuators. Every failed, stale, superseded or blocked source attempt clears both plans.
///
/// The state holds the values the reference stores, as it stores them (`None` is
/// `Value::None`, the power is the source's `electric_power_w` as given).
#[derive(Debug, Clone)]
pub struct ThermalTrackingPolicy {
    active: Value,
    pending: Value,
    active_power: Value,
    pending_power: Value,
    source_stamp: Value,
    source_fingerprint: Value,
    zone_id: Value,
    max_plan_revision: Value,
    operator_revision: Value,
    absence_since: Value,
    absence_last_checked: Value,
}

impl Default for ThermalTrackingPolicy {
    fn default() -> Self {
        Self {
            active: Value::None,
            pending: Value::None,
            active_power: Value::Tuple(Vec::new()),
            pending_power: Value::Tuple(Vec::new()),
            source_stamp: Value::None,
            source_fingerprint: Value::None,
            zone_id: Value::None,
            max_plan_revision: Value::None,
            operator_revision: Value::None,
            absence_since: Value::None,
            absence_last_checked: Value::None,
        }
    }
}

/// The arguments of `response` besides `allowed` and `reason`.
struct Grant {
    plan: Value,
    band: Value,
    position: usize,
    target: Value,
    lower: Value,
    upper: Value,
    valid_until: Value,
    heating_allowed: Value,
}

/// What `propose` reads of its arguments for every response.
struct Call<'a> {
    settings: &'a Value,
    request: &'a Value,
    now: &'a Value,
    now_dt: &'a DateTime,
    operator: &'a Value,
    manual: Value,
}

impl ThermalTrackingPolicy {
    /// `ThermalTrackingPolicy()`: an empty policy; no previous success is restored.
    #[must_use]
    pub fn new() -> Self {
        Self::default()
    }

    /// The private attributes, named as in the reference (`_active`, ...), for comparing
    /// the state with it.
    #[must_use]
    pub fn state(&self) -> Vec<(&'static str, Value)> {
        vec![
            ("_active", self.active.clone()),
            ("_pending", self.pending.clone()),
            ("_active_power", self.active_power.clone()),
            ("_pending_power", self.pending_power.clone()),
            ("_source_stamp", self.source_stamp.clone()),
            ("_source_fingerprint", self.source_fingerprint.clone()),
            ("_zone_id", self.zone_id.clone()),
            ("_max_plan_revision", self.max_plan_revision.clone()),
            ("_operator_revision", self.operator_revision.clone()),
            ("_absence_since", self.absence_since.clone()),
            ("_absence_last_checked", self.absence_last_checked.clone()),
        ]
    }

    fn clear_plans(&mut self) {
        self.active = Value::None;
        self.pending = Value::None;
        self.active_power = Value::Tuple(Vec::new());
        self.pending_power = Value::Tuple(Vec::new());
    }

    /// `response(allowed, reason, ...)`.
    fn response(
        &self,
        call: &Call<'_>,
        allowed: bool,
        reason: &str,
        (comfort_required, absence_ready): (bool, bool),
        grant: Option<Grant>,
    ) -> Result<Value> {
        let zone_id = attribute(call.request, "zone_id")?;
        let revision = attribute(call.operator, "control_revision")?;
        let identity = format!(
            "{}:{}:{}:{reason}",
            zone_id.str(),
            revision.str(),
            call.now_dt.isoformat('T')?
        );
        let proposal_id = format!("tracking-{}", &sha256_hex(&identity)[..24]);
        let (plan_id, plan_revision, plan_issued_at) = match &grant {
            Some(grant) if truth(&grant.plan) => (
                attribute(&grant.plan, "plan_id")?.clone(),
                attribute(&grant.plan, "revision")?.clone(),
                Some(attribute(&grant.plan, "issued_at")?.clone()),
            ),
            _ => (Value::None, Value::None, None),
        };
        let (interval_start, interval_end) = match &grant {
            Some(grant) if truth(&grant.band) => (
                attribute(&grant.band, "start_datetime")?.clone(),
                attribute(&grant.band, "end_datetime")?.clone(),
            ),
            _ => (Value::None, Value::None),
        };
        let quiet = equals(
            attribute(call.operator, "control_mode")?,
            &Value::from("quiet"),
        )?;
        let operation = attribute(call.settings, "operation")?.clone();
        let electric_power = match &grant {
            Some(grant) if allowed && truth(&self.active_power) => subscript(
                &self.active_power,
                index_of(&grant.plan, grant.position, &grant.band)?,
            )?,
            _ => Value::None,
        };
        let manual = &call.manual;
        let (target, lower, upper, valid_until, heating_allowed) = match grant {
            Some(grant) => (
                grant.target,
                grant.lower,
                grant.upper,
                grant.valid_until,
                grant.heating_allowed,
            ),
            None => (
                manual.clone(),
                manual.clone(),
                manual.clone(),
                Value::None,
                Value::Bool(true),
            ),
        };
        build(
            thermal_tracking_proposal(),
            vec![
                ("pilot_tracking_allowed", Value::Bool(allowed)),
                (
                    "proposal_kind",
                    Value::from(if allowed {
                        "tracking"
                    } else {
                        "manual_fallback"
                    }),
                ),
                ("proposal_id", Value::from(proposal_id.as_str())),
                ("zone_id", zone_id.clone()),
                ("plan_id", plan_id),
                ("plan_revision", plan_revision),
                ("basis_control_revision", revision.clone()),
                ("manual_target_c", manual.clone()),
                ("target_temperature_c", target),
                ("min_temperature_c", lower),
                ("max_temperature_c", upper),
                ("issued_at", call.now.clone()),
                ("valid_until", valid_until),
                ("interval_start", interval_start),
                ("interval_end", interval_end),
                ("plan_issued_at", plan_issued_at.unwrap_or(Value::None)),
                ("require_comfort", Value::Bool(comfort_required)),
                ("absence_delay_satisfied", Value::Bool(absence_ready)),
                ("quiet_max_fan", Value::from(if quiet { 2 } else { 3 })),
                ("reason", Value::from(reason)),
                ("operation", operation),
                ("heating_allowed", heating_allowed),
                ("electric_power_w", electric_power),
            ],
        )
    }

    /// `deny(reason)`: clear the plans and the absence timer, then the denial, which
    /// requires comfort.
    fn deny(&mut self, call: &Call<'_>, reason: &str) -> Result<Value> {
        self.clear_plans();
        self.absence_since = Value::None;
        self.absence_last_checked = Value::None;
        self.response(call, false, reason, (true, false), None)
    }

    /// `propose(settings, request, now=now)`: a bounded current target, or a denial that
    /// means manual fallback. `settings` is a `ThermalTrackingSettings`, `request` a
    /// `ThermalTrackingRequest`, `now` a timezone-aware date-time; the state changes as in
    /// the reference, also where it then raises.
    ///
    /// # Errors
    ///
    /// `ValueError` for a naive `now`; the `ValidationError` of the proposal; the errors of
    /// Python's operations on fields that `model_construct` filled with other values.
    #[allow(clippy::too_many_lines)]
    pub fn propose(&mut self, settings: &Value, request: &Value, now: &Value) -> Result<Value> {
        let now_dt = as_datetime(now).ok_or_else(|| no_tzinfo(now))?;
        if now_dt.tz.is_none() || now_dt.utcoffset()?.is_none() {
            return Err(Error::value(
                "Tracking evaluation requires a timezone-aware clock",
            ));
        }
        let clock_dt: DateTime = convert(&tz::utc(), now_dt, false)?;
        let clock = from_datetime(clock_dt.clone());
        let operator = attribute(request, "operator")?;
        let call = Call {
            settings,
            request,
            now,
            now_dt,
            operator,
            manual: attribute(operator, "target_temperature_c")?.clone(),
        };
        let manual = &call.manual;
        let continuous = equals(
            attribute(settings, "operation")?,
            &Value::from("continuous"),
        )?;
        let setting = |name: &str| attribute(settings, name);
        let minus_30 = Value::from(-30);
        let age =
            |value: &Value| -> Result<Value> { Ok(Value::Float(seconds_between(&clock, value)?)) };

        if !truth(setting("enabled")?) {
            return self.deny(&call, "pilot_disabled");
        }
        let zone_id = attribute(request, "zone_id")?;
        if !equals(zone_id, setting("zone_id")?)? {
            return self.deny(&call, "zone_mismatch");
        }
        if !equals(&self.zone_id, zone_id)? {
            self.clear_plans();
            self.source_stamp = Value::None;
            self.source_fingerprint = Value::None;
            self.max_plan_revision = Value::None;
            self.operator_revision = Value::None;
            self.zone_id = zone_id.clone();
        }
        if equals(attribute(operator, "master_power")?, &Value::from("Off"))? {
            return self.deny(&call, "manual_off");
        }
        if equals(attribute(operator, "control_mode")?, &Value::from("direct"))? {
            return self.deny(&call, "manual_direct_mode");
        }
        let pilot_expires_at = attribute(request, "pilot_expires_at")?;
        if !continuous
            && (matches!(pilot_expires_at, Value::None)
                || compare(pilot_expires_at, &clock, CompareOp::Le)?)
        {
            return self.deny(&call, "pilot_expired");
        }
        let operator_age = age(attribute(operator, "observed_at")?)?;
        let room_age = age(attribute(request, "room_observed_at")?)?;
        if !between(
            &minus_30,
            &operator_age,
            setting("operator_max_age_seconds")?,
        )? {
            return self.deny(&call, "operator_stale_or_future");
        }
        if !between(&minus_30, &room_age, setting("room_max_age_seconds")?)? {
            return self.deny(&call, "room_stale_or_future");
        }
        let control_revision = attribute(operator, "control_revision")?;
        if !equals(&self.operator_revision, control_revision)? {
            self.clear_plans();
            self.absence_since = Value::None;
            self.absence_last_checked = Value::None;
            self.operator_revision = control_revision.clone();
        }

        let source = attribute(request, "source")?;
        let dump =
            model_dump_json(source, &DumpOptions::default(), None).map_err(|e| Error::Other {
                class: e.class,
                message: e.message,
            })?;
        let fingerprint = Value::from(sha256_hex(&dump).as_str());
        let source_issued = attribute(source, "issued_at")?;
        if !matches!(self.source_stamp, Value::None)
            && (compare(source_issued, &self.source_stamp, CompareOp::Lt)?
                || (equals(source_issued, &self.source_stamp)?
                    && !equals(&fingerprint, &self.source_fingerprint)?))
        {
            return self.deny(&call, "source_out_of_order_or_conflicting");
        }
        self.source_stamp = source_issued.clone();
        self.source_fingerprint = fingerprint;
        if !between(
            &minus_30,
            &age(source_issued)?,
            setting("source_max_age_seconds")?,
        )? {
            return self.deny(&call, "source_stale_or_future");
        }
        let status = attribute(source, "status")?;
        let latest = attribute(source, "plan")?;
        if !(equals(status, &Value::from("optimal"))? || equals(status, &Value::from("feasible"))?)
            || matches!(latest, Value::None)
        {
            return self.deny(&call, "source_has_no_current_success");
        }
        if !truth(attribute(source, "physical_checks_passed")?) {
            return self.deny(&call, "source_physical_checks_missing");
        }
        let room = attribute(request, "room_temperature_c")?;
        if !continuous
            && (truth(attribute(source, "recovery_active")?)
                || compare(
                    room,
                    &sub(manual, setting("cold_guard_below_manual_c")?)?,
                    CompareOp::Lt,
                )?)
        {
            return self.deny(&call, "cold_or_recovery_use_manual_mpc");
        }
        if !continuous
            && compare(
                room,
                &add(manual, setting("measured_room_ceiling_above_manual_c")?)?,
                CompareOp::Ge,
            )?
        {
            return self.deny(&call, "room_above_pilot_ceiling");
        }
        if !equals(attribute(latest, "zone_id")?, zone_id)? {
            return self.deny(&call, "plan_zone_mismatch");
        }
        if !equals(
            attribute(latest, "basis_control_revision")?,
            control_revision,
        )? {
            return self.deny(&call, "manual_revision_changed");
        }
        let latest_revision = attribute(latest, "revision")?;
        if !matches!(self.max_plan_revision, Value::None)
            && compare(latest_revision, &self.max_plan_revision, CompareOp::Lt)?
        {
            return self.deny(&call, "plan_revision_out_of_order");
        }
        self.max_plan_revision = latest_revision.clone();
        if compare(attribute(latest, "valid_until")?, &clock, CompareOp::Le)? {
            return self.deny(&call, "source_plan_expired");
        }

        let presence = attribute(request, "presence")?;
        let verified_at = attribute(presence, "verified_at")?;
        let presence_fresh = truth(attribute(presence, "valid")?)
            && !matches!(verified_at, Value::None)
            && between(
                &minus_30,
                &age(verified_at)?,
                setting("presence_max_age_seconds")?,
            )?;
        let present = attribute(presence, "present")?;
        let verified_absence = presence_fresh
            && is_bool(present, false)
            && (continuous || is_bool(attribute(presence, "require_comfort")?, false));
        let mut absence_ready = false;
        if verified_absence {
            if matches!(self.absence_since, Value::None)
                || matches!(self.absence_last_checked, Value::None)
                || compare(
                    &age(&self.absence_last_checked)?,
                    setting("presence_max_age_seconds")?,
                    CompareOp::Gt,
                )?
            {
                self.absence_since = clock.clone();
            }
            self.absence_last_checked = clock.clone();
            absence_ready = compare(
                &age(&self.absence_since)?,
                setting("absence_delay_seconds")?,
                CompareOp::Ge,
            )?;
        } else {
            self.absence_since = Value::None;
            self.absence_last_checked = Value::None;
        }
        let absent_since = attribute(presence, "absent_since")?;
        if verified_absence
            && !matches!(absent_since, Value::None)
            && !matches!(verified_at, Value::None)
        {
            absence_ready = between(absent_since, verified_at, &clock)?
                && compare(
                    &age(absent_since)?,
                    setting("absence_delay_seconds")?,
                    CompareOp::Ge,
                )?;
        }
        let correction = attribute(request, "presence_correction")?;
        let correction_holds = !matches!(correction, Value::None)
            && equals(attribute(correction, "zone_id")?, zone_id)?
            && compare(attribute(correction, "issued_at")?, &clock, CompareOp::Le)?
            && compare(&clock, attribute(correction, "valid_until")?, CompareOp::Lt)?;
        if correction_holds {
            if equals(attribute(correction, "kind")?, &Value::from("comfort"))? {
                absence_ready = false;
            } else if continuous && !(presence_fresh && is_bool(present, true)) {
                absence_ready = true;
            }
        }
        let comfort_required = !absence_ready;
        let flags = (comfort_required, absence_ready);

        if !matches!(self.pending, Value::None) && current_at(&self.pending, &clock)?.is_some() {
            self.active = std::mem::replace(&mut self.pending, Value::None);
            self.active_power =
                std::mem::replace(&mut self.pending_power, Value::Tuple(Vec::new()));
        }
        let source_power = attribute(source, "electric_power_w")?;
        if current_at(latest, &clock)?.is_some() {
            self.active = latest.clone();
            self.active_power = source_power.clone();
        } else {
            let pending = &self.pending;
            let replace = matches!(pending, Value::None)
                || compare(attribute(pending, "valid_until")?, &clock, CompareOp::Le)?
                || !equals(attribute(pending, "zone_id")?, zone_id)?
                || !equals(
                    attribute(pending, "basis_control_revision")?,
                    control_revision,
                )?
                || compare(
                    &age(attribute(pending, "issued_at")?)?,
                    setting("source_max_age_seconds")?,
                    CompareOp::Gt,
                )?
                || compare(
                    attribute(first_interval(latest)?, "start_datetime")?,
                    attribute(first_interval(pending)?, "start_datetime")?,
                    CompareOp::Le,
                )?;
            if replace {
                self.pending = latest.clone();
                self.pending_power = source_power.clone();
            }
        }
        let active = self.active.clone();
        if matches!(active, Value::None) {
            return self.response(&call, false, "waiting_for_current_interval", flags, None);
        }
        if compare(attribute(&active, "valid_until")?, &clock, CompareOp::Le)?
            || !equals(attribute(&active, "zone_id")?, zone_id)?
            || !equals(
                attribute(&active, "basis_control_revision")?,
                control_revision,
            )?
            || compare(
                &age(attribute(&active, "issued_at")?)?,
                setting("source_max_age_seconds")?,
                CompareOp::Gt,
            )?
        {
            self.active = Value::None;
            self.active_power = Value::Tuple(Vec::new());
            return self.response(
                &call,
                false,
                "active_plan_expired_or_superseded",
                flags,
                None,
            );
        }
        let Some((position, band)) = current_at(&active, &clock)? else {
            return self.response(&call, false, "no_current_interval", flags, None);
        };
        let band_min = attribute(&band, "min_temperature_c")?;
        let mut lower = if continuous {
            py_max(setting("minimum_temperature_c")?, &[band_min])?
        } else {
            let decreased = sub(manual, setting("max_decrease_c")?)?;
            py_max(&Value::Float(16.0), &[band_min, &decreased])?
        };
        if comfort_required {
            let tolerance = if continuous {
                setting("occupied_tolerance_c")?.clone()
            } else {
                Value::from(0)
            };
            lower = py_max(&lower, &[&sub(manual, &tolerance)?])?;
        }
        let upper = py_min(
            attribute(&band, "max_temperature_c")?,
            &[&maximum_for_target(settings, manual)?],
        )?;
        if compare(&lower, &upper, CompareOp::Gt)? {
            return self.deny(&call, "plan_and_manual_bounds_disjoint");
        }
        let target = py_min(
            &upper,
            &[&py_max(
                &lower,
                &[attribute(&band, "target_temperature_c")?],
            )?],
        )?;
        let mut heating_allowed = attribute(&band, "heating_allowed")?.clone();
        if truth(&heating_allowed) && continuous && truth(&self.active_power) {
            let power = subscript(&self.active_power, index_of(&active, position, &band)?)?;
            heating_allowed = Value::Bool(
                compare(&power, &Value::Float(1.0), CompareOp::Gt)?
                    || compare(room, &lower, CompareOp::Lt)?,
            );
        }
        let lease_end = from_datetime(add_seconds_value(
            &instant(&clock_dt)?,
            setting("lease_seconds")?,
        )?);
        let active_until = attribute(&active, "valid_until")?;
        let pilot_bound = if !continuous && !matches!(pilot_expires_at, Value::None) {
            pilot_expires_at
        } else {
            active_until
        };
        // Python evaluates the condition of the correction again; it raised nothing above.
        let correction_bound = if correction_holds {
            attribute(correction, "valid_until")?
        } else {
            active_until
        };
        let until = py_min(
            &lease_end,
            &[
                pilot_bound,
                active_until,
                attribute(&band, "end_datetime")?,
                correction_bound,
            ],
        )?;
        if compare(&until, &clock, CompareOp::Le)? {
            return self.deny(&call, "no_current_execution_lease");
        }
        let reason = if continuous {
            "continuous_room_control"
        } else {
            "bounded_target_only_tracking_not_full_optimization"
        };
        self.response(
            &call,
            true,
            reason,
            flags,
            Some(Grant {
                plan: active,
                band,
                position,
                target,
                lower,
                upper,
                valid_until: until,
                heating_allowed,
            }),
        )
    }
}
