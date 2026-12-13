//! `thermal/thermalmodels.py`: the data transfer objects of thermal planning, declared on
//! `eos-pydantic` with the date-time types of `eos-pydantic-time`, and the two room models
//! as structs for the functions of this crate.

use std::cmp::Ordering;
use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, Meta, ModelBuilder, ModelClass, ModelValidatorFn, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_pydantic_time as pt;
use eos_pydantic_time::value::fn_error;
use eos_time::pystr;

use crate::error::{Error, Result};
use crate::fields::{datetime_field, float_field, float_of, get, thermal_config, unexpected};

/// `FiniteNumber = Annotated[float, Field(strict=True, allow_inf_nan=False)]`.
#[must_use]
pub fn finite_number() -> Type {
    Type::annotated(
        Type::Float,
        vec![
            Meta::Strict(true),
            Meta::General {
                pattern: None,
                strip_whitespace: None,
                allow_inf_nan: Some(false),
            },
        ],
    )
}

/// `NonnegativeRevision = Annotated[int, Field(strict=True, ge=0)]`.
#[must_use]
pub fn nonnegative_revision() -> Type {
    Type::annotated(
        Type::Int,
        vec![Meta::Strict(true), Meta::Ge(Value::from(0))],
    )
}

/// `NonemptyText = Annotated[str, StringConstraints(strict=True, min_length=1),
/// AfterValidator(_require_nonblank)]`.
#[must_use]
pub fn nonempty_text() -> Type {
    let mut metadata = Meta::string_constraints(Some(true), Some(1), None, None, None);
    metadata.push(Meta::after("_require_nonblank", |value| {
        let Some(text) = value.as_str_like() else {
            return Err(unexpected("NonemptyText"));
        };
        if pystr::strip(text).is_empty() {
            return Err(FnError::Value(
                "Thermal identifiers and sources must not be blank".into(),
            ));
        }
        Ok(value.clone())
    }));
    Type::annotated(Type::Str, metadata)
}

/// `UTCDatetime = Annotated[AwareDatetime, AfterValidator(_as_utc)]`.
#[must_use]
pub fn utc_datetime() -> Type {
    pt::utc_datetime()
}

/// An after model validator that checks the instance and returns it.
pub(crate) fn model_after(
    check: impl Fn(&Value) -> std::result::Result<(), FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| {
        check(model).map(|()| model.clone())
    }))
}

/// `a <op> b` of two date-time fields in UTC.
fn compare_datetimes(model: &Value, a: &str, b: &str) -> std::result::Result<Ordering, FnError> {
    datetime_field(model, a)?
        .py_cmp(datetime_field(model, b)?)
        .map_err(|e| fn_error(&e))
}

/// The four effective rates of an RC2 class: `gain` is the name of its input gain.
fn rc2_builder(name: &str, gain: &str) -> ModelBuilder {
    let mut builder = ModelBuilder::new(name)
        .config(thermal_config())
        .subclass_of(thermal_model());
    for field in [
        "room_loss_per_hour",
        "room_mass_exchange_per_hour",
        "mass_capacity_ratio",
        gain,
    ] {
        builder = builder.field(field, finite_number(), Field::required().gt(0));
    }
    builder
}

/// `ThermalModel`: the base of the thermal models, a strict, immutable data transfer object
/// without fields (`extra="forbid"`, `allow_inf_nan=False`, `frozen=True`).
pub fn thermal_model() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalModel")
            .config(thermal_config())
            .build()
    })
}

/// `ThermalRC2Parameters`: legacy room/mass dynamics with mean electrical power as input.
pub fn thermal_rc2_parameters() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS
        .get_or_init(|| rc2_builder("ThermalRC2Parameters", "electric_gain_kelvin_per_kwh").build())
}

/// `ThermalBuildingRC2Parameters`: room/mass dynamics with delivered thermal input.
pub fn thermal_building_rc2_parameters() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        rc2_builder("ThermalBuildingRC2Parameters", "heat_gain_kelvin_per_kwh").build()
    })
}

/// `ThermalObservation`: a timestamped observation of at least one channel.
pub fn thermal_observation() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalObservation")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("observed_at", utc_datetime(), Field::required())
            .field(
                "room_temperature_c",
                Type::optional(finite_number()),
                Field::default(Value::None),
            )
            .field(
                "outdoor_temperature_c",
                Type::optional(finite_number()),
                Field::default(Value::None),
            )
            .field(
                "electric_power_w",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(0),
            )
            .model_validator(
                "require_observed_channel",
                model_after(|model| {
                    let mut empty = true;
                    for name in [
                        "room_temperature_c",
                        "outdoor_temperature_c",
                        "electric_power_w",
                    ] {
                        empty &= matches!(get(model, name), Some(Value::None));
                    }
                    if empty {
                        return Err(FnError::Value(
                            "A thermal observation requires at least one measured channel".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `ThermalState`: an estimated room/mass state with its observation boundary.
pub fn thermal_state() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalState")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("estimated_at", utc_datetime(), Field::required())
            .field("based_on_observed_at", utc_datetime(), Field::required())
            .field("room_temperature_c", finite_number(), Field::required())
            .field("mass_temperature_c", finite_number(), Field::required())
            .model_validator(
                "check_observation_boundary",
                model_after(|model| {
                    if compare_datetimes(model, "based_on_observed_at", "estimated_at")?
                        == Ordering::Greater
                    {
                        return Err(FnError::Value(
                            "Observation time must not follow state estimation time".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// The fields and the validator of `ThermalComfortBand`, the base of `TemperatureInterval`.
fn comfort_band_builder(name: &str) -> ModelBuilder {
    ModelBuilder::new(name)
        .config(thermal_config())
        .field("min_temperature_c", finite_number(), Field::required())
        .field("target_temperature_c", finite_number(), Field::required())
        .field("max_temperature_c", finite_number(), Field::required())
        .model_validator(
            "check_temperature_order",
            model_after(|model| {
                let minimum = float_field(model, "min_temperature_c")?;
                let target = float_field(model, "target_temperature_c")?;
                let maximum = float_field(model, "max_temperature_c")?;
                if !(minimum <= target && target <= maximum) {
                    return Err(FnError::Value(
                        "Temperatures must satisfy minimum <= target <= maximum".into(),
                    ));
                }
                Ok(())
            }),
        )
}

/// `ThermalComfortBand`: room-temperature bounds and a target within them.
pub fn thermal_comfort_band() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        comfort_band_builder("ThermalComfortBand")
            .subclass_of(thermal_model())
            .build()
    })
}

/// `TemperatureInterval(ThermalComfortBand)`: a half-open room-target interval.
pub fn temperature_interval() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        comfort_band_builder("TemperatureInterval")
            .subclass_of(thermal_comfort_band())
            .field("start_datetime", utc_datetime(), Field::required())
            .field("end_datetime", utc_datetime(), Field::required())
            .field("heating_allowed", Type::Bool, Field::default(true))
            .field(
                "defrost_rate_per_run_hour",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(0),
            )
            .field(
                "defrost_extra_electric_w",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(0),
            )
            .field(
                "defrost_probability",
                Type::optional(finite_number()),
                Field::default(Value::None).ge(0).le(1),
            )
            .model_validator(
                "check_time_order",
                model_after(|model| {
                    if compare_datetimes(model, "end_datetime", "start_datetime")?
                        != Ordering::Greater
                    {
                        return Err(FnError::Value(
                            "Interval end must follow interval start".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `ThermalPlan`: a versioned single-zone room curve with an execution lease.
pub fn thermal_plan() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("ThermalPlan")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("zone_id", nonempty_text(), Field::required())
            .field("plan_id", nonempty_text(), Field::required())
            .field("source", nonempty_text(), Field::required())
            .field("revision", nonnegative_revision(), Field::required())
            .field(
                "basis_control_revision",
                nonnegative_revision(),
                Field::required(),
            )
            .field("issued_at", utc_datetime(), Field::required())
            .field("valid_until", utc_datetime(), Field::required())
            .field(
                "intervals",
                Type::tuple_of(Type::Model(Arc::clone(temperature_interval()))),
                Field::required().min_length(1).max_length(384),
            )
            .field(
                "defrost_flags",
                Type::tuple_of(Type::Str),
                Field::default(Value::Tuple(Vec::new())),
            )
            .model_validator(
                "check_lease_and_horizon",
                model_after(check_lease_and_horizon),
            )
            .build()
    })
}

/// `ThermalPlan.check_lease_and_horizon`.
fn check_lease_and_horizon(model: &Value) -> std::result::Result<(), FnError> {
    if compare_datetimes(model, "valid_until", "issued_at")? != Ordering::Greater {
        return Err(FnError::Value(
            "Plan validity must end after issue time".into(),
        ));
    }
    let Some(Value::Tuple(intervals)) = get(model, "intervals") else {
        return Err(unexpected("intervals"));
    };
    for pair in intervals.windows(2) {
        let end = datetime_field(&pair[0], "end_datetime")?;
        let start = datetime_field(&pair[1], "start_datetime")?;
        if !end.eq(start).map_err(|e| fn_error(&e))? {
            return Err(FnError::Value(
                "Plan intervals must be ordered and contiguous".into(),
            ));
        }
    }
    let (Some(first), Some(last)) = (intervals.first(), intervals.last()) else {
        return Err(FnError::Other(eos_pydantic::value::PyErrorValue {
            class: "IndexError".into(),
            message: "tuple index out of range".into(),
        }));
    };
    let valid_until = datetime_field(model, "valid_until")?;
    let order = valid_until
        .py_cmp(datetime_field(first, "start_datetime")?)
        .map_err(|e| fn_error(&e))?;
    if order != Ordering::Greater {
        return Err(FnError::Value(
            "Plan lease must overlap the interval horizon".into(),
        ));
    }
    let order = valid_until
        .py_cmp(datetime_field(last, "end_datetime")?)
        .map_err(|e| fn_error(&e))?;
    if order == Ordering::Greater {
        return Err(FnError::Value(
            "Plan horizon must cover the lease end".into(),
        ));
    }
    Ok(())
}

/// The room model of `thermal/thermallearning.py`: `RoomModel = ThermalRC2Parameters |
/// ThermalBuildingRC2Parameters`, with the four rates of either class.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct RoomModel {
    /// Which class the rates belong to.
    pub kind: RoomModelKind,
    /// `room_loss_per_hour`.
    pub room_loss_per_hour: f64,
    /// `room_mass_exchange_per_hour`.
    pub room_mass_exchange_per_hour: f64,
    /// `mass_capacity_ratio`.
    pub mass_capacity_ratio: f64,
    /// `electric_gain_kelvin_per_kwh` of [`RoomModelKind::Electric`] or
    /// `heat_gain_kelvin_per_kwh` of [`RoomModelKind::Building`].
    pub gain_kelvin_per_kwh: f64,
}

/// The class of a [`RoomModel`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum RoomModelKind {
    /// `ThermalRC2Parameters` (electrical input).
    Electric,
    /// `ThermalBuildingRC2Parameters` (delivered thermal input).
    Building,
}

impl RoomModel {
    /// The model of a validated instance of either class.
    ///
    /// # Errors
    ///
    /// `TypeError` for an instance of another class.
    pub fn from_instance(instance: &Value) -> Result<Self> {
        let Value::Model(model) = instance else {
            return Err(Error::Type("A thermal room model is required".into()));
        };
        let (kind, gain) = if Arc::ptr_eq(&model.class, thermal_rc2_parameters()) {
            (RoomModelKind::Electric, "electric_gain_kelvin_per_kwh")
        } else if Arc::ptr_eq(&model.class, thermal_building_rc2_parameters()) {
            (RoomModelKind::Building, "heat_gain_kelvin_per_kwh")
        } else {
            return Err(Error::Type("A thermal room model is required".into()));
        };
        let class = &model.class.name;
        Ok(Self {
            kind,
            room_loss_per_hour: float_of(instance, class, "room_loss_per_hour")?,
            room_mass_exchange_per_hour: float_of(instance, class, "room_mass_exchange_per_hour")?,
            mass_capacity_ratio: float_of(instance, class, "mass_capacity_ratio")?,
            gain_kelvin_per_kwh: float_of(instance, class, gain)?,
        })
    }

    /// `ThermalRC2Parameters(...)` or `ThermalBuildingRC2Parameters(...)` of the rates,
    /// validated.
    ///
    /// # Errors
    ///
    /// The `ValidationError` of rates the class refuses.
    pub fn to_instance(&self) -> Result<Value> {
        let (class, gain) = match self.kind {
            RoomModelKind::Electric => (thermal_rc2_parameters(), "electric_gain_kelvin_per_kwh"),
            RoomModelKind::Building => (
                thermal_building_rc2_parameters(),
                "heat_gain_kelvin_per_kwh",
            ),
        };
        crate::fields::build(
            class,
            vec![
                ("room_loss_per_hour", Value::Float(self.room_loss_per_hour)),
                (
                    "room_mass_exchange_per_hour",
                    Value::Float(self.room_mass_exchange_per_hour),
                ),
                (
                    "mass_capacity_ratio",
                    Value::Float(self.mass_capacity_ratio),
                ),
                (gain, Value::Float(self.gain_kelvin_per_kwh)),
            ],
        )
    }
}
