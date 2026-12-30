//! `thermal/thermaldistribution.py`: the lumped air and water heat distribution, its
//! settings models, its exact zero-order-hold dynamics and the heat accounting of one step.
//!
//! The functions take the settings as structs ([`Distribution`]), made from validated
//! instances with [`Distribution::from_instance`]. The checks of the reference for an
//! argument of the wrong class (`TypeError("A typed thermal distribution setting is
//! required")`) cannot be reached with them; the room model is a [`RoomModel`] of either
//! class, and the electrical one is refused as in the reference.

use std::sync::{Arc, OnceLock};

use eos_numeric::NdArray;
use eos_numeric::{njit, py};
use eos_pydantic::schema::{Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::Value;
use eos_scipy::linalg::expm;
use eos_scipy::openblas::matrix_dot_vector;

use crate::error::{Error, Result};
use crate::fields::{
    build_with_numpy, float_field, float_of, get, items_of, optional_bool_of, optional_float,
    optional_float_of, optional_str_of, str_of, str_tuple, strict_finite_float, thermal_config,
    unexpected,
};
use crate::thermalmodels::{
    RoomModel, RoomModelKind, finite_number, model_after, nonempty_text, thermal_model,
};

// --------------------------------------------------------------------------------------
// The models
// --------------------------------------------------------------------------------------

/// `Positive = Annotated[float, Field(strict=True, allow_inf_nan=False, gt=0)]`.
fn positive() -> Type {
    strict_finite_float(Some(0), None)
}

/// `Nonnegative = Annotated[float, Field(strict=True, allow_inf_nan=False, ge=0)]`.
fn nonnegative() -> Type {
    strict_finite_float(None, Some(0))
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

/// `DistributionTemperatureBounds`: the finite domain of an additional node.
pub fn distribution_temperature_bounds_model() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("DistributionTemperatureBounds")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("min_temperature_c", finite_number(), Field::required())
            .field("max_temperature_c", finite_number(), Field::required())
            .model_validator(
                "ordered_bounds",
                model_after(|model| {
                    if float_field(model, "min_temperature_c")?
                        > float_field(model, "max_temperature_c")?
                    {
                        return Err(FnError::Value(
                            "Distribution temperature minimum must not exceed maximum".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `DirectDistributionSettings`: heat enters the room immediately.
pub fn direct_distribution_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("DirectDistributionSettings")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field(
                "kind",
                literal(&["direct"]),
                Field::default("direct").keep_default(),
            )
            .build()
    })
}

/// `AirFanLevel`: a declared mixing conductance and optional fan electricity.
pub fn air_fan_level() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("AirFanLevel")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("level_id", nonempty_text(), Field::required())
            .field("conductance_w_per_k", positive(), Field::required())
            .field(
                "electric_power_w",
                Type::optional(nonnegative()),
                Field::default(Value::None),
            )
            .field(
                "electricity_included_in_cop",
                Type::optional(Type::Bool),
                Field::default(Value::None).strict(true),
            )
            .build()
    })
}

/// `AirDistributionSettings`: a near-unit air node exchanging heat with the room.
pub fn air_distribution_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("AirDistributionSettings")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field(
                "kind",
                literal(&["air"]),
                Field::default("air").keep_default(),
            )
            .field("air_capacity_j_per_k", positive(), Field::required())
            .field(
                "air_temperature_bounds",
                Type::Model(Arc::clone(distribution_temperature_bounds_model())),
                Field::required(),
            )
            .field(
                "fan_levels",
                Type::tuple_of(Type::Model(Arc::clone(air_fan_level()))),
                Field::required().min_length(1).max_length(32),
            )
            .field("default_fan_level_id", nonempty_text(), Field::required())
            .field(
                "circulation_operation",
                Type::optional(literal(&["fixed_entire_horizon"])),
                Field::default(Value::None),
            )
            .model_validator(
                "named_fan_levels",
                model_after(|model| {
                    let Some(Value::Tuple(levels)) = get(model, "fan_levels") else {
                        return Err(unexpected("fan_levels"));
                    };
                    let mut identifiers = Vec::with_capacity(levels.len());
                    for level in levels {
                        identifiers.push(
                            get(level, "level_id")
                                .and_then(Value::as_str_like)
                                .ok_or_else(|| unexpected("level_id"))?,
                        );
                    }
                    let mut distinct = identifiers.clone();
                    distinct.sort_unstable();
                    distinct.dedup();
                    if distinct.len() != identifiers.len() {
                        return Err(FnError::Value("Air fan level IDs must be unique".into()));
                    }
                    let default = get(model, "default_fan_level_id")
                        .and_then(Value::as_str_like)
                        .ok_or_else(|| unexpected("default_fan_level_id"))?;
                    if !identifiers.contains(&default) {
                        return Err(FnError::Value(
                            "Default fan level must reference a declared level".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `WaterBufferSettings`: one mixed buffer with a known transfer to the loop water.
pub fn water_buffer_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        ModelBuilder::new("WaterBufferSettings")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("capacity_j_per_k", positive(), Field::required())
            .field(
                "temperature_bounds",
                Type::Model(Arc::clone(distribution_temperature_bounds_model())),
                Field::required(),
            )
            .field(
                "transfer_conductance_w_per_k",
                Type::optional(positive()),
                Field::default(Value::None),
            )
            .field(
                "transfer_mass_flow_kg_per_s",
                Type::optional(nonnegative()),
                Field::default(Value::None),
            )
            .field(
                "fluid_specific_heat_j_per_kg_k",
                Type::optional(positive()),
                Field::default(Value::None),
            )
            .model_validator(
                "require_identified_transfer",
                model_after(|model| {
                    let set = |name: &str| !matches!(get(model, name), Some(Value::None));
                    let direct = set("transfer_conductance_w_per_k");
                    let flow = set("transfer_mass_flow_kg_per_s");
                    let specific_heat = set("fluid_specific_heat_j_per_kg_k");
                    if direct == flow {
                        return Err(FnError::Value(
                            "Buffer requires exactly one transfer conductance or mass flow".into(),
                        ));
                    }
                    if flow && !specific_heat {
                        return Err(FnError::Value(
                            "Buffer mass flow requires declared fluid specific heat".into(),
                        ));
                    }
                    if direct && specific_heat {
                        return Err(FnError::Value(
                            "Specific heat is unused with an explicit buffer conductance".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `WaterDistributionSettings`: loop-water and metal/slab nodes with linear conductances.
pub fn water_distribution_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let bounds = || Type::Model(Arc::clone(distribution_temperature_bounds_model()));
        ModelBuilder::new("WaterDistributionSettings")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field(
                "kind",
                literal(&["water"]),
                Field::default("water").keep_default(),
            )
            .field(
                "emitter_type",
                literal(&["radiator", "underfloor"]),
                Field::required(),
            )
            .field("water_capacity_j_per_k", positive(), Field::required())
            .field("emitter_capacity_j_per_k", positive(), Field::required())
            .field(
                "water_to_emitter_conductance_w_per_k",
                positive(),
                Field::required(),
            )
            .field(
                "emitter_to_room_conductance_w_per_k",
                positive(),
                Field::required(),
            )
            .field("water_temperature_bounds", bounds(), Field::required())
            .field("emitter_temperature_bounds", bounds(), Field::required())
            .field(
                "buffer",
                Type::optional(Type::Model(Arc::clone(water_buffer_settings()))),
                Field::default(Value::None),
            )
            .field(
                "source_mass_flow_kg_per_s",
                Type::optional(nonnegative()),
                Field::default(Value::None),
            )
            .field(
                "fluid_specific_heat_j_per_kg_k",
                Type::optional(positive()),
                Field::default(Value::None),
            )
            .field(
                "pump_electric_power_w",
                Type::optional(nonnegative()),
                Field::default(Value::None),
            )
            .field(
                "pump_electricity_included_in_cop",
                Type::optional(Type::Bool),
                Field::default(Value::None).strict(true),
            )
            .field(
                "circulation_operation",
                Type::optional(literal(&["fixed_entire_horizon"])),
                Field::default(Value::None),
            )
            .model_validator(
                "require_known_fluid_heat",
                model_after(|model| {
                    if !matches!(get(model, "source_mass_flow_kg_per_s"), Some(Value::None))
                        && matches!(
                            get(model, "fluid_specific_heat_j_per_kg_k"),
                            Some(Value::None)
                        )
                    {
                        return Err(FnError::Value(
                            "Source mass flow requires declared fluid specific heat".into(),
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `ThermalDistributionSettings = Annotated[Direct... | Air... | Water...,
/// Field(discriminator="kind")]`: the union for a field, which takes
/// `Field::discriminator("kind")`.
#[must_use]
pub fn thermal_distribution_settings() -> Type {
    Type::Union(vec![
        Type::Model(Arc::clone(direct_distribution_settings())),
        Type::Model(Arc::clone(air_distribution_settings())),
        Type::Model(Arc::clone(water_distribution_settings())),
    ])
}

/// `DistributionStepResult`: the model-integrated heat accounting of one step.
pub fn distribution_step_result() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let mut builder = ModelBuilder::new("DistributionStepResult")
            .config(thermal_config())
            .subclass_of(thermal_model())
            .field("state_names", Type::tuple_of(Type::Str), Field::required())
            .field(
                "temperatures_c",
                Type::tuple_of(finite_number()),
                Field::required(),
            );
        for name in [
            "source_thermal_energy_j",
            "delivered_to_room_energy_j",
            "outdoor_heat_loss_j",
            "stored_energy_change_j",
            "building_stored_energy_change_j",
            "distribution_stored_energy_change_j",
            "total_energy_balance_error_j",
            "building_energy_balance_error_j",
        ] {
            builder = builder.field(name, finite_number(), Field::required());
        }
        builder
            .field(
                "buffer_to_water_energy_j",
                Type::optional(finite_number()),
                Field::default(Value::None),
            )
            .field(
                "modeled_return_temperature_c",
                Type::optional(finite_number()),
                Field::default(Value::None),
            )
            .field(
                "return_temperature_is_measured",
                Type::Literal(vec![Value::Bool(false)]),
                Field::default(false),
            )
            .field(
                "source_flow_conductance_w_per_k",
                Type::optional(finite_number()),
                Field::default(Value::None),
            )
            .field(
                "endpoint_temperature_bound_violation_c",
                nonnegative(),
                Field::required(),
            )
            .field(
                "quality_flags",
                Type::tuple_of(Type::Str),
                Field::required(),
            )
            .build()
    })
}

// --------------------------------------------------------------------------------------
// The settings as structs
// --------------------------------------------------------------------------------------

/// The fields of a `DistributionTemperatureBounds`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct TemperatureBounds {
    /// `min_temperature_c`.
    pub min_temperature_c: f64,
    /// `max_temperature_c`.
    pub max_temperature_c: f64,
}

/// The fields of an `AirFanLevel`.
#[derive(Debug, Clone, PartialEq)]
pub struct FanLevel {
    /// `level_id`.
    pub level_id: String,
    /// `conductance_w_per_k`.
    pub conductance_w_per_k: f64,
    /// `electric_power_w`.
    pub electric_power_w: Option<f64>,
    /// `electricity_included_in_cop`.
    pub electricity_included_in_cop: Option<bool>,
}

/// The fields of an `AirDistributionSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct AirDistribution {
    /// `air_capacity_j_per_k`.
    pub air_capacity_j_per_k: f64,
    /// `air_temperature_bounds`.
    pub air_temperature_bounds: TemperatureBounds,
    /// `fan_levels`.
    pub fan_levels: Vec<FanLevel>,
    /// `default_fan_level_id`.
    pub default_fan_level_id: String,
    /// `circulation_operation == "fixed_entire_horizon"` (`False` for `None`).
    pub circulation_fixed_entire_horizon: bool,
}

/// `WaterDistributionSettings.emitter_type`.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum EmitterType {
    /// `"radiator"`.
    Radiator,
    /// `"underfloor"`.
    Underfloor,
}

/// The fields of a `WaterBufferSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterBuffer {
    /// `capacity_j_per_k`.
    pub capacity_j_per_k: f64,
    /// `temperature_bounds`.
    pub temperature_bounds: TemperatureBounds,
    /// `transfer_conductance_w_per_k`.
    pub transfer_conductance_w_per_k: Option<f64>,
    /// `transfer_mass_flow_kg_per_s`.
    pub transfer_mass_flow_kg_per_s: Option<f64>,
    /// `fluid_specific_heat_j_per_kg_k`.
    pub fluid_specific_heat_j_per_kg_k: Option<f64>,
}

/// The fields of a `WaterDistributionSettings`.
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct WaterDistribution {
    /// `emitter_type`.
    pub emitter_type: EmitterType,
    /// `water_capacity_j_per_k`.
    pub water_capacity_j_per_k: f64,
    /// `emitter_capacity_j_per_k`.
    pub emitter_capacity_j_per_k: f64,
    /// `water_to_emitter_conductance_w_per_k`.
    pub water_to_emitter_conductance_w_per_k: f64,
    /// `emitter_to_room_conductance_w_per_k`.
    pub emitter_to_room_conductance_w_per_k: f64,
    /// `water_temperature_bounds`.
    pub water_temperature_bounds: TemperatureBounds,
    /// `emitter_temperature_bounds`.
    pub emitter_temperature_bounds: TemperatureBounds,
    /// `buffer`.
    pub buffer: Option<WaterBuffer>,
    /// `source_mass_flow_kg_per_s`.
    pub source_mass_flow_kg_per_s: Option<f64>,
    /// `fluid_specific_heat_j_per_kg_k`.
    pub fluid_specific_heat_j_per_kg_k: Option<f64>,
    /// `pump_electric_power_w`.
    pub pump_electric_power_w: Option<f64>,
    /// `pump_electricity_included_in_cop`.
    pub pump_electricity_included_in_cop: Option<bool>,
    /// `circulation_operation == "fixed_entire_horizon"` (`False` for `None`).
    pub circulation_fixed_entire_horizon: bool,
}

/// A `ThermalDistributionSettings`: one of the three classes.
#[derive(Debug, Clone, PartialEq)]
pub enum Distribution {
    /// `DirectDistributionSettings`.
    Direct,
    /// `AirDistributionSettings`.
    Air(AirDistribution),
    /// `WaterDistributionSettings`.
    Water(WaterDistribution),
}

fn bounds_of(model: &Value, class: &str, name: &str) -> Result<TemperatureBounds> {
    let bounds = get(model, name)
        .ok_or_else(|| Error::Type(format!("{class}.{name} is not a validated field")))?;
    let inner = "DistributionTemperatureBounds";
    Ok(TemperatureBounds {
        min_temperature_c: float_of(bounds, inner, "min_temperature_c")?,
        max_temperature_c: float_of(bounds, inner, "max_temperature_c")?,
    })
}

fn circulation_of(model: &Value, class: &str) -> Result<bool> {
    Ok(optional_str_of(model, class, "circulation_operation")?.is_some())
}

impl Distribution {
    /// The settings of a validated instance of one of the three classes.
    ///
    /// # Errors
    ///
    /// `TypeError("A typed thermal distribution setting is required")` for another value.
    pub fn from_instance(instance: &Value) -> Result<Self> {
        let Value::Model(model) = instance else {
            return Err(Error::Type(
                "A typed thermal distribution setting is required".into(),
            ));
        };
        let class = model.class.name.as_str();
        if Arc::ptr_eq(&model.class, direct_distribution_settings()) {
            return Ok(Self::Direct);
        }
        if Arc::ptr_eq(&model.class, air_distribution_settings()) {
            let mut fan_levels = Vec::new();
            for level in items_of(instance, class, "fan_levels")? {
                let inner = "AirFanLevel";
                fan_levels.push(FanLevel {
                    level_id: str_of(level, inner, "level_id")?,
                    conductance_w_per_k: float_of(level, inner, "conductance_w_per_k")?,
                    electric_power_w: optional_float_of(level, inner, "electric_power_w")?,
                    electricity_included_in_cop: optional_bool_of(
                        level,
                        inner,
                        "electricity_included_in_cop",
                    )?,
                });
            }
            return Ok(Self::Air(AirDistribution {
                air_capacity_j_per_k: float_of(instance, class, "air_capacity_j_per_k")?,
                air_temperature_bounds: bounds_of(instance, class, "air_temperature_bounds")?,
                fan_levels,
                default_fan_level_id: str_of(instance, class, "default_fan_level_id")?,
                circulation_fixed_entire_horizon: circulation_of(instance, class)?,
            }));
        }
        if Arc::ptr_eq(&model.class, water_distribution_settings()) {
            let buffer = match get(instance, "buffer") {
                Some(Value::None) => None,
                Some(buffer) => {
                    let inner = "WaterBufferSettings";
                    Some(WaterBuffer {
                        capacity_j_per_k: float_of(buffer, inner, "capacity_j_per_k")?,
                        temperature_bounds: bounds_of(buffer, inner, "temperature_bounds")?,
                        transfer_conductance_w_per_k: optional_float_of(
                            buffer,
                            inner,
                            "transfer_conductance_w_per_k",
                        )?,
                        transfer_mass_flow_kg_per_s: optional_float_of(
                            buffer,
                            inner,
                            "transfer_mass_flow_kg_per_s",
                        )?,
                        fluid_specific_heat_j_per_kg_k: optional_float_of(
                            buffer,
                            inner,
                            "fluid_specific_heat_j_per_kg_k",
                        )?,
                    })
                }
                None => {
                    return Err(Error::Type(format!(
                        "{class}.buffer is not a validated field"
                    )));
                }
            };
            let emitter_type = match str_of(instance, class, "emitter_type")?.as_str() {
                "radiator" => EmitterType::Radiator,
                "underfloor" => EmitterType::Underfloor,
                _ => {
                    return Err(Error::Type(format!(
                        "{class}.emitter_type is not a validated field"
                    )));
                }
            };
            let float = |name: &str| float_of(instance, class, name);
            let optional = |name: &str| optional_float_of(instance, class, name);
            return Ok(Self::Water(WaterDistribution {
                emitter_type,
                water_capacity_j_per_k: float("water_capacity_j_per_k")?,
                emitter_capacity_j_per_k: float("emitter_capacity_j_per_k")?,
                water_to_emitter_conductance_w_per_k: float(
                    "water_to_emitter_conductance_w_per_k",
                )?,
                emitter_to_room_conductance_w_per_k: float("emitter_to_room_conductance_w_per_k")?,
                water_temperature_bounds: bounds_of(instance, class, "water_temperature_bounds")?,
                emitter_temperature_bounds: bounds_of(
                    instance,
                    class,
                    "emitter_temperature_bounds",
                )?,
                buffer,
                source_mass_flow_kg_per_s: optional("source_mass_flow_kg_per_s")?,
                fluid_specific_heat_j_per_kg_k: optional("fluid_specific_heat_j_per_kg_k")?,
                pump_electric_power_w: optional("pump_electric_power_w")?,
                pump_electricity_included_in_cop: optional_bool_of(
                    instance,
                    class,
                    "pump_electricity_included_in_cop",
                )?,
                circulation_fixed_entire_horizon: circulation_of(instance, class)?,
            }));
        }
        Err(Error::Type(
            "A typed thermal distribution setting is required".into(),
        ))
    }
}

/// The argument `flow_or_fan: str | float | None` (a fan level ID of an air distribution, a
/// source mass flow in kg/s of a water distribution). Ints and bools are what Python can
/// pass in its place: `_number` takes an int and refuses a bool.
#[derive(Debug, Clone, PartialEq)]
pub enum FlowOrFan {
    /// `None`.
    None,
    /// A `str`.
    Text(String),
    /// A `float`.
    Float(f64),
    /// An `int`.
    Int(i64),
    /// A `bool`.
    Bool(bool),
}

// --------------------------------------------------------------------------------------
// The functions
// --------------------------------------------------------------------------------------

const DIRECT_REFUSES_SIGNAL: &str = "Direct distribution does not accept a flow/fan signal";

/// `distribution_state_names`: the full state order, room and building mass first.
#[must_use]
pub fn distribution_state_names(distribution: &Distribution) -> Vec<&'static str> {
    let mut names = vec!["room_temperature_c", "mass_temperature_c"];
    match distribution {
        Distribution::Air(_) => names.push("air_temperature_c"),
        Distribution::Water(water) => {
            names.extend(["water_temperature_c", "emitter_temperature_c"]);
            if water.buffer.is_some() {
                names.push("buffer_temperature_c");
            }
        }
        Distribution::Direct => {}
    }
    names
}

/// `distribution_additional_state_names`: the names after the room and the mass.
#[must_use]
pub fn distribution_additional_state_names(distribution: &Distribution) -> Vec<&'static str> {
    distribution_state_names(distribution).split_off(2)
}

/// `distribution_temperature_bounds`: `(min, max)` of each additional node.
#[must_use]
pub fn distribution_temperature_bounds(distribution: &Distribution) -> Vec<(f64, f64)> {
    let bounds = match distribution {
        Distribution::Air(air) => vec![air.air_temperature_bounds],
        Distribution::Water(water) => {
            let mut bounds = vec![
                water.water_temperature_bounds,
                water.emitter_temperature_bounds,
            ];
            // `if distribution.buffer:` is the truth of a model instance, always true.
            if let Some(buffer) = &water.buffer {
                bounds.push(buffer.temperature_bounds);
            }
            bounds
        }
        Distribution::Direct => return Vec::new(),
    };
    bounds
        .iter()
        .map(|bound| (bound.min_temperature_c, bound.max_temperature_c))
        .collect()
}

/// `_fan`: the selected fan level of an air distribution.
fn fan<'a>(distribution: &'a AirDistribution, selector: &FlowOrFan) -> Result<&'a FanLevel> {
    let wanted = match selector {
        FlowOrFan::None => distribution.default_fan_level_id.as_str(),
        FlowOrFan::Text(text) => text.as_str(),
        _ => {
            return Err(Error::value(
                "Air distribution requires a declared fan level ID",
            ));
        }
    };
    distribution
        .fan_levels
        .iter()
        .find(|level| level.level_id == wanted)
        .ok_or_else(|| Error::value("Unknown air fan level ID"))
}

/// `_number` of a float.
fn number(value: f64, name: &str, nonnegative: bool) -> Result<f64> {
    if !value.is_finite() {
        return Err(Error::value(format!("{name} must be finite and numeric")));
    }
    if nonnegative && value < 0.0 {
        return Err(Error::value(format!("{name} must be nonnegative")));
    }
    Ok(value)
}

/// `_number` of a `flow_or_fan` that is no `str` and no `None`.
fn number_of_signal(value: &FlowOrFan, name: &str, nonnegative: bool) -> Result<f64> {
    match value {
        FlowOrFan::Float(float) => number(*float, name, nonnegative),
        FlowOrFan::Int(int) => {
            if nonnegative && *int < 0 {
                return Err(Error::value(format!("{name} must be nonnegative")));
            }
            #[allow(clippy::cast_precision_loss)]
            Ok(*int as f64)
        }
        FlowOrFan::Bool(_) | FlowOrFan::Text(_) | FlowOrFan::None => {
            Err(Error::value(format!("{name} must be finite and numeric")))
        }
    }
}

/// `source_temperature_state_index`: the water node that receives the source heat.
#[must_use]
pub fn source_temperature_state_index(distribution: &Distribution) -> Option<usize> {
    match distribution {
        Distribution::Water(water) => Some(if water.buffer.is_some() { 4 } else { 2 }),
        _ => None,
    }
}

/// `source_flow_conductance_w_per_k`: the known primary mass flow times the fluid's
/// specific heat, `None` when it is not identified.
///
/// # Errors
///
/// `ValueError` for a signal the distribution does not take, and for a flow that is not
/// finite, negative or without a declared specific heat.
pub fn source_flow_conductance_w_per_k(
    distribution: &Distribution,
    flow_or_fan: &FlowOrFan,
) -> Result<Option<f64>> {
    let water = match distribution {
        Distribution::Water(water) => water,
        Distribution::Air(air) => {
            fan(air, flow_or_fan)?;
            return Ok(None);
        }
        Distribution::Direct => {
            if *flow_or_fan != FlowOrFan::None {
                return Err(Error::value(DIRECT_REFUSES_SIGNAL));
            }
            return Ok(None);
        }
    };
    if let FlowOrFan::Text(_) = flow_or_fan {
        return Err(Error::value("Water source flow override must be in kg/s"));
    }
    let mass_flow = match flow_or_fan {
        FlowOrFan::None => water.source_mass_flow_kg_per_s,
        signal => Some(number_of_signal(signal, "Source mass flow", true)?),
    };
    let Some(mass_flow) = mass_flow else {
        return Ok(None);
    };
    let Some(cp) = water.fluid_specific_heat_j_per_kg_k else {
        return Err(Error::value(
            "A source flow override requires declared fluid specific heat",
        ));
    };
    number(mass_flow * cp, "Source flow heat conductance", true).map(Some)
}

/// `distribution_electric_power_w`: the declared continuous electricity outside the COP,
/// and its flags.
///
/// # Errors
///
/// The errors of [`source_flow_conductance_w_per_k`] and of the fan selection.
pub fn distribution_electric_power_w(
    distribution: &Distribution,
    flow_or_fan: &FlowOrFan,
) -> Result<(Option<f64>, Vec<&'static str>)> {
    let (power, included, fixed) = match distribution {
        Distribution::Direct => {
            if *flow_or_fan != FlowOrFan::None {
                return Err(Error::value(DIRECT_REFUSES_SIGNAL));
            }
            return Ok((Some(0.0), Vec::new()));
        }
        Distribution::Air(air) => {
            let level = fan(air, flow_or_fan)?;
            (
                level.electric_power_w,
                level.electricity_included_in_cop,
                air.circulation_fixed_entire_horizon,
            )
        }
        Distribution::Water(water) => {
            source_flow_conductance_w_per_k(distribution, flow_or_fan)?;
            (
                water.pump_electric_power_w,
                water.pump_electricity_included_in_cop,
                water.circulation_fixed_entire_horizon,
            )
        }
    };
    if !fixed {
        return Ok((None, vec!["distribution_circulation_operation_unknown"]));
    }
    let mut flags = vec!["distribution_circulation_fixed_entire_horizon"];
    if included == Some(true) {
        flags.push("distribution_electricity_already_in_cop");
        return Ok((Some(0.0), flags));
    }
    let (Some(power), Some(_)) = (power, included) else {
        flags.push("distribution_electricity_power_or_boundary_unknown");
        return Ok((None, flags));
    };
    flags.push("distribution_electricity_additional_outside_cop");
    Ok((Some(power), flags))
}

/// `distribution_quality_flags`: the physical approximations and the unidentified source
/// consistency.
///
/// # Errors
///
/// The errors of [`distribution_electric_power_w`].
pub fn distribution_quality_flags(
    distribution: &Distribution,
    flow_or_fan: &FlowOrFan,
) -> Result<Vec<&'static str>> {
    let (_, mut flags) = distribution_electric_power_w(distribution, flow_or_fan)?;
    let water = match distribution {
        Distribution::Direct => return Ok(flags),
        Distribution::Air(_) => {
            flags.push("lumped_air_mixing_not_cfd_or_verified_native_fan_behavior");
            return Ok(flags);
        }
        Distribution::Water(water) => water,
    };
    flags.extend([
        "linear_water_emitter_ua_not_full_hydraulics",
        "return_temperature_is_mixed_model_proxy",
    ]);
    if source_flow_conductance_w_per_k(distribution, flow_or_fan)?.is_none() {
        flags.push("supply_output_consistency_unknown");
    }
    if water.emitter_type == EmitterType::Underfloor {
        flags.push("slab_capacity_must_not_duplicate_building_mass");
    }
    Ok(flags)
}

/// `distribution_capacities_j_per_k`: the absolute building capacities from the thermal
/// gain, then the declared capacities of the additional nodes.
///
/// # Errors
///
/// `TypeError` for the electrical room model, `ZeroDivisionError` for a zero gain, and
/// `ValueError` for capacities that are not finite and positive.
pub fn distribution_capacities_j_per_k(
    building: &RoomModel,
    distribution: &Distribution,
) -> Result<Vec<f64>> {
    if building.kind != RoomModelKind::Building {
        return Err(Error::Type(
            "Distribution requires a thermal building model, not electrical gain".into(),
        ));
    }
    let room = py::true_div(3_600_000.0, building.gain_kelvin_per_kwh)?;
    let mut values = vec![room, room * building.mass_capacity_ratio];
    match distribution {
        Distribution::Air(air) => values.push(air.air_capacity_j_per_k),
        Distribution::Water(water) => {
            values.extend([water.water_capacity_j_per_k, water.emitter_capacity_j_per_k]);
            if let Some(buffer) = &water.buffer {
                values.push(buffer.capacity_j_per_k);
            }
        }
        Distribution::Direct => {}
    }
    if !values.iter().all(|value| value.is_finite()) || values.iter().any(|value| *value <= 0.0) {
        return Err(Error::value(
            "Absolute thermal capacities lie outside numerical support",
        ));
    }
    Ok(values)
}

/// `_buffer_transfer`: the transfer conductance of a buffer.
fn buffer_transfer(buffer: &WaterBuffer) -> Result<f64> {
    if let Some(conductance) = buffer.transfer_conductance_w_per_k {
        return Ok(conductance);
    }
    let (Some(flow), Some(cp)) = (
        buffer.transfer_mass_flow_kg_per_s,
        buffer.fluid_specific_heat_j_per_kg_k,
    ) else {
        return Err(Error::value("Buffer transfer is not identified"));
    };
    number(flow * cp, "Buffer transfer heat conductance", true)
}

/// The continuous dynamics `dT/dt = A T + B Q + E Tout` of `_continuous_dynamics`.
struct Continuous {
    /// `a`, `n x n` in C order.
    a: Vec<f64>,
    /// `b`.
    b: Vec<f64>,
    /// `e`.
    e: Vec<f64>,
    /// The capacities.
    capacities: Vec<f64>,
    /// `loss` (W/K).
    loss: f64,
}

/// `connect(i, j, conductance)` of `_continuous_dynamics`.
fn connect(a: &mut [f64], capacities: &[f64], i: usize, j: usize, conductance: f64) {
    let n = capacities.len();
    a[i * n + i] -= conductance / capacities[i];
    a[i * n + j] += conductance / capacities[i];
    a[j * n + j] -= conductance / capacities[j];
    a[j * n + i] += conductance / capacities[j];
}

/// `_continuous_dynamics`.
fn continuous_dynamics(
    building: &RoomModel,
    distribution: &Distribution,
    flow_or_fan: &FlowOrFan,
) -> Result<Continuous> {
    let capacities = distribution_capacities_j_per_k(building, distribution)?;
    let n = capacities.len();
    let mut a = vec![0.0; n * n];
    let mut b = vec![0.0; n];
    let mut e = vec![0.0; n];
    let loss = building.room_loss_per_hour * capacities[0] / 3600.0;
    let exchange = building.room_mass_exchange_per_hour * capacities[0] / 3600.0;
    connect(&mut a, &capacities, 0, 1, exchange);
    a[0] -= loss / capacities[0];
    e[0] = loss / capacities[0];
    let mut source = 0;
    match distribution {
        Distribution::Air(air) => {
            let conductance = fan(air, flow_or_fan)?.conductance_w_per_k;
            connect(&mut a, &capacities, 0, 2, conductance);
            source = 2;
        }
        Distribution::Water(water) => {
            source_flow_conductance_w_per_k(distribution, flow_or_fan)?;
            let room = water.emitter_to_room_conductance_w_per_k;
            connect(&mut a, &capacities, 0, 3, room);
            let emitter = water.water_to_emitter_conductance_w_per_k;
            connect(&mut a, &capacities, 2, 3, emitter);
            source = 2;
            if let Some(buffer) = &water.buffer {
                connect(&mut a, &capacities, 2, 4, buffer_transfer(buffer)?);
                source = 4;
            }
        }
        Distribution::Direct => {
            if *flow_or_fan != FlowOrFan::None {
                return Err(Error::value(DIRECT_REFUSES_SIGNAL));
            }
        }
    }
    b[source] = 1.0 / capacities[source];
    let finite = |values: &[f64]| values.iter().all(|value| value.is_finite());
    if !(finite(&a) && finite(&b) && finite(&e)) || !loss.is_finite() {
        return Err(Error::value(
            "Distribution coefficients lie outside numerical support",
        ));
    }
    Ok(Continuous {
        a,
        b,
        e,
        capacities,
        loss,
    })
}

/// `expm(augmented * dt)` of a square matrix in C order.
fn expm_scaled(augmented: &[f64], size: usize, dt: f64) -> Result<NdArray<f64>> {
    let scaled: Vec<f64> = augmented.iter().map(|value| value * dt).collect();
    let matrix =
        NdArray::from_vec(&[size, size], scaled).map_err(|e| Error::value(format!("{e:?}")))?;
    expm(&matrix).map_err(|e| Error::from_exception(&e))
}

/// The exact zero-order-hold transition of `build_distribution_dynamics`:
/// `next_T = A T + B Q + E Tout` for one interval.
#[derive(Debug, Clone, PartialEq)]
pub struct DistributionDynamics {
    /// `A`, `n x n` in C order. The reference returns the view `transition[:n, :n]`.
    pub a: NdArray<f64>,
    /// `B`, the view `transition[:n, n]` in the reference.
    pub b: Vec<f64>,
    /// `E`, the view `transition[:n, n + 1]` in the reference.
    pub e: Vec<f64>,
}

/// `build_distribution_dynamics`: exact ZOH `A`, `B`, `E` of one interval of `seconds`.
///
/// # Errors
///
/// `ValueError` for a duration that is not finite and nonnegative, the errors of the
/// settings and the capacities, and for a transition that is not finite.
pub fn build_distribution_dynamics(
    building: &RoomModel,
    distribution: &Distribution,
    seconds: f64,
    flow_or_fan: &FlowOrFan,
) -> Result<DistributionDynamics> {
    let dt = number(seconds, "Step duration", true)?;
    let Continuous { a, b, e, .. } = continuous_dynamics(building, distribution, flow_or_fan)?;
    let n = b.len();
    let size = n + 2;
    let mut augmented = vec![0.0; size * size];
    for i in 0..n {
        augmented[i * size..i * size + n].copy_from_slice(&a[i * n..(i + 1) * n]);
        augmented[i * size + n] = b[i];
        augmented[i * size + n + 1] = e[i];
    }
    let transition = expm_scaled(&augmented, size, dt)?;
    let t = transition.as_slice();
    if !t.iter().all(|value| value.is_finite()) {
        return Err(Error::value("Distribution transition is nonfinite"));
    }
    let mut a = Vec::with_capacity(n * n);
    for i in 0..n {
        a.extend_from_slice(&t[i * size..i * size + n]);
    }
    let a = NdArray::from_vec(&[n, n], a).map_err(|e| Error::value(format!("{e:?}")))?;
    Ok(DistributionDynamics {
        a,
        b: (0..n).map(|i| t[i * size + n]).collect(),
        e: (0..n).map(|i| t[i * size + n + 1]).collect(),
    })
}

/// `step_distribution`: integrates one interval and audits the source, building and
/// distribution heat balances. Returns the validated `DistributionStepResult`.
///
/// # Errors
///
/// `ValueError` for inputs that are not finite (or negative where they must not be), a
/// state of another length than the nodes, results that are not finite; the errors of
/// the settings; the `ValidationError` of the result model.
pub fn step_distribution(
    building: &RoomModel,
    distribution: &Distribution,
    temperatures_c: &[f64],
    thermal_power_w: f64,
    outdoor_temperature_c: f64,
    seconds: f64,
    flow_or_fan: &FlowOrFan,
) -> Result<Value> {
    let dt = number(seconds, "Step duration", true)?;
    let power = number(thermal_power_w, "Delivered thermal power", true)?;
    let outside = number(outdoor_temperature_c, "Outdoor temperature", false)?;
    let Continuous {
        a,
        b,
        e,
        capacities,
        loss,
    } = continuous_dynamics(building, distribution, flow_or_fan)?;
    let n = b.len();
    if temperatures_c.len() != n {
        return Err(Error::value(
            "Distribution temperature state length does not match its nodes",
        ));
    }
    let mut initial = Vec::with_capacity(n);
    for value in temperatures_c {
        initial.push(number(*value, "State temperature", false)?);
    }
    let size = 2 * n + 2;
    let mut augmented = vec![0.0; size * size];
    for i in 0..n {
        augmented[i * size..i * size + n].copy_from_slice(&a[i * n..(i + 1) * n]);
        augmented[i * size + n] = b[i];
        augmented[i * size + n + 1] = e[i];
        augmented[(n + 2 + i) * size + i] = 1.0;
    }
    let transition = expm_scaled(&augmented, size, dt)?;
    let mut start = initial.clone();
    start.extend([power, outside]);
    start.extend(std::iter::repeat_n(0.0, n));
    let value = matrix_dot_vector(transition.as_slice(), size, size, &start);
    if !value.iter().all(|v| v.is_finite()) {
        return Err(Error::value(
            "Distribution step produced nonfinite temperatures or integrals",
        ));
    }
    let (final_, integral) = (&value[..n], &value[n + 2..]);
    let source_energy = power * dt;
    let mut delivered = source_energy;
    let mut buffer_energy = None;
    match distribution {
        Distribution::Air(air) => {
            delivered = fan(air, flow_or_fan)?.conductance_w_per_k * (integral[2] - integral[0]);
        }
        Distribution::Water(water) => {
            delivered = water.emitter_to_room_conductance_w_per_k * (integral[3] - integral[0]);
            if let Some(buffer) = &water.buffer {
                buffer_energy = Some(buffer_transfer(buffer)? * (integral[4] - integral[2]));
            }
        }
        Distribution::Direct => {}
    }
    let outdoors = loss * (integral[0] - outside * dt);
    let delta: Vec<f64> = (0..n)
        .map(|k| capacities[k] * (final_[k] - initial[k]))
        .collect();
    // `max(bound_error, below, above)` keeps the first largest value: the error stays the
    // Python float 0.0 until a NumPy term exceeds it, and is a NumPy scalar from then on.
    let mut bound_error = 0.0;
    let mut bound_error_is_numpy = false;
    for (k, (lower, upper)) in distribution_temperature_bounds(distribution)
        .into_iter()
        .enumerate()
    {
        let k = k + 2;
        for term in [
            lower - py::min(initial[k], final_[k]),
            py::max(initial[k], final_[k]) - upper,
        ] {
            if term > bound_error {
                bound_error = term;
                bound_error_is_numpy = true;
            }
        }
    }
    // `max(0.0, bound_error)` returns the Python 0.0 unless the error is larger.
    let bound_error_is_numpy = bound_error_is_numpy && bound_error > 0.0;
    let mut numpy = vec!["temperatures_c", "buffer_to_water_energy_j"];
    if bound_error_is_numpy {
        numpy.push("endpoint_temperature_bound_violation_c");
    }
    let total = njit::sum(&delta);
    let building_sum = njit::sum(&delta[..2]);
    let fields = vec![
        (
            "state_names",
            str_tuple(&distribution_state_names(distribution)),
        ),
        (
            "temperatures_c",
            Value::Tuple(final_.iter().map(|v| Value::Float(*v)).collect()),
        ),
        ("source_thermal_energy_j", Value::Float(source_energy)),
        ("delivered_to_room_energy_j", Value::Float(delivered)),
        ("outdoor_heat_loss_j", Value::Float(outdoors)),
        ("stored_energy_change_j", Value::Float(total)),
        (
            "building_stored_energy_change_j",
            Value::Float(building_sum),
        ),
        (
            "distribution_stored_energy_change_j",
            Value::Float(njit::sum(&delta[2..])),
        ),
        (
            "total_energy_balance_error_j",
            Value::Float(total - source_energy + outdoors),
        ),
        (
            "building_energy_balance_error_j",
            Value::Float(building_sum - delivered + outdoors),
        ),
        ("buffer_to_water_energy_j", optional_float(buffer_energy)),
        (
            "modeled_return_temperature_c",
            match distribution {
                Distribution::Water(_) => Value::Float(final_[2]),
                _ => Value::None,
            },
        ),
        (
            "source_flow_conductance_w_per_k",
            optional_float(source_flow_conductance_w_per_k(distribution, flow_or_fan)?),
        ),
        (
            "endpoint_temperature_bound_violation_c",
            Value::Float(py::max(0.0, bound_error)),
        ),
        (
            "quality_flags",
            str_tuple(&distribution_quality_flags(distribution, flow_or_fan)?),
        ),
    ];
    build_with_numpy(distribution_step_result(), fields, &numpy)
}
