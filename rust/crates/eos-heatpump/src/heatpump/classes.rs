//! The pydantic models of `akkudoktoreos/devices/heatpump.py`, declared on `eos-pydantic` as
//! the Python classes declare them.
//!
//! Every model is a subclass of `HeatPumpModel(PydanticBaseModel)`: the config of
//! `PydanticBaseModel` (`arbitrary_types_allowed`, `use_enum_values`, `validate_assignment`)
//! with `extra="forbid"`, `frozen=True` and `allow_inf_nan=False`, and the private `_uuid`.
//! Each class is built once; a field of a model type refers to that one class (`eos-pydantic`
//! compares model classes by identity). The model validators read the instance into its
//! typed struct ([`super::models`]) and run the checks there.

use std::sync::{Arc, OnceLock};

use eos_coremodel::pydantic::{pydantic_base_config, pydantic_base_model};
use eos_pydantic::schema::{
    Config, Extra, Field, Meta, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{PyErrorValue, Value};

use super::models::{self, FromInstance};
use crate::error::Error;

/// The module of the classes, as `__module__` gives it.
pub const MODULE: &str = "akkudoktoreos.devices.heatpump";

/// `HeatPumpPresetId`: the identifiers of the catalog profiles, in the order of the
/// `Literal`.
pub const HEAT_PUMP_PRESET_IDS: [&str; 27] = [
    "aira_12",
    "aira_6",
    "aira_8",
    "alpha_08",
    "alpha_11",
    "hoval_ultrasource_b_comfort_c_17_measured",
    "lambda_10L",
    "lambda_13L",
    "lambda_15L",
    "lambda_20L",
    "lambda_35L",
    "lg_12",
    "mitsubishi_13_10",
    "pana_l5",
    "pana_l7",
    "pana_l9",
    "panasonic_vz12ske",
    "stiebel_07_2",
    "stiebel_10_2",
    "vaillant_105",
    "vaillant_35",
    "vaillant_55",
    "vaillant_75",
    "viessmann_250A",
    "weishaupt_11",
    "wolf_cha07",
    "wolf_cha10",
];

/// The literals of `HeatPumpProfile.heat_pump_type`.
pub const HEAT_PUMP_TYPES: [&str; 6] = [
    "air_to_water",
    "air_to_air",
    "brine_to_water",
    "water_to_water",
    "brine_to_air",
    "water_to_air",
];

/// The literals of `HeatPumpProvenance.quality`.
pub const PROVENANCE_QUALITIES: [&str; 4] = [
    "unverified_html",
    "user_supplied",
    "manufacturer_documented",
    "measured",
];

/// The literals of `HeatPumpProvenance.electric_power_basis`.
pub const ELECTRIC_POWER_BASES: [&str; 3] = ["total_system", "compressor_only", "unspecified"];

/// The literals of `HeatPumpProfile.operating_point_interpolation`.
pub const OPERATING_POINT_INTERPOLATIONS: [&str; 2] = ["exact", "linear_common_heat"];

/// The literals of `HeatPumpDefrostSettings.mode`.
pub const DEFROST_MODES: [&str; 3] = ["off", "html_heuristic", "frost_physics"];

/// `HeatPumpPresetId` as a field type (`Literal[...]` of the catalog identifiers).
#[must_use]
pub fn heat_pump_preset_id() -> Type {
    literal(&HEAT_PUMP_PRESET_IDS)
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|value| Value::from(*value)).collect())
}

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

/// `FiniteNumber | None`.
fn optional_finite_number() -> Type {
    Type::optional(finite_number())
}

/// `Identifier = Annotated[str, StringConstraints(strict=True, min_length=1,
/// strip_whitespace=False)]`.
#[must_use]
pub fn identifier() -> Type {
    Type::annotated(
        Type::Str,
        Meta::string_constraints(Some(true), Some(1), None, None, Some(false)),
    )
}

/// `tuple[str, ...]`.
fn str_tuple() -> Type {
    Type::tuple_of(Type::Str)
}

fn empty_tuple() -> Value {
    Value::Tuple(Vec::new())
}

/// `HeatPumpModel.model_config` over `PydanticBaseModel`'s.
#[must_use]
pub fn heat_pump_config() -> Config {
    Config {
        extra: Extra::Forbid,
        frozen: true,
        allow_inf_nan: false,
        ..pydantic_base_config()
    }
}

/// `class <name>(HeatPumpModel):` with its docstring.
fn heat_pump_model(name: &str, doc: &str) -> ModelBuilder {
    pydantic_base_model(name)
        .module(MODULE)
        .config(heat_pump_config())
        .doc(doc)
}

/// The error a model validator raises for an instance its typed struct cannot hold.
fn unported(error: &Error) -> FnError {
    FnError::Other(PyErrorValue {
        class: "Unported".to_owned(),
        message: error.to_string(),
    })
}

/// A `@model_validator(mode="after")` that reads the instance into `T` and runs `check`,
/// which returns the text of the `ValueError` it raises.
fn after<T: FromInstance + 'static>(
    check: impl Fn(&T) -> Option<&'static str> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| {
        let typed = T::from_instance(model).map_err(|error| unported(&error))?;
        match check(&typed) {
            Some(message) => Err(FnError::Value(message.to_owned())),
            None => Ok(model.clone()),
        }
    }))
}

macro_rules! class {
    ($(#[$meta:meta])* $name:ident, $build:expr) => {
        $(#[$meta])*
        #[must_use]
        pub fn $name() -> &'static Arc<ModelClass> {
            static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
            CLASS.get_or_init(|| $build)
        }
    };
}

class!(
    /// `HeatPumpCOPPoint`.
    heat_pump_cop_point,
    heat_pump_model(
        "HeatPumpCOPPoint",
        "A COP sample at explicit outdoor and delivery rating temperatures."
    )
    .field("outdoor_temperature_c", finite_number(), Field::required())
    .field("delivery_temperature_c", finite_number(), Field::required())
    .field("cop", finite_number(), Field::required().gt(0))
    .build()
);

class!(
    /// `HeatPumpCapacityPoint`.
    heat_pump_capacity_point,
    heat_pump_model(
        "HeatPumpCapacityPoint",
        "A delivered-thermal power sample; this is not electrical input power."
    )
    .field("outdoor_temperature_c", finite_number(), Field::required())
    .field("delivery_temperature_c", finite_number(), Field::required())
    .field("thermal_power_w", finite_number(), Field::required().ge(0))
    .build()
);

class!(
    /// `HeatPumpOperatingPoint` with `require_named_source`.
    heat_pump_operating_point,
    heat_pump_model(
        "HeatPumpOperatingPoint",
        "A paired heat/electric rating, distinct from independent min/max ranges.\n\n\
         Interpolation across heat load is meaningful only at matching weather and\n\
         delivery conditions. Source-labelled nominal, part-load and maximum tests\n\
         must not be mistaken for a fixed-COP map at every compressor load."
    )
    .field("outdoor_temperature_c", finite_number(), Field::required())
    .field("delivery_temperature_c", finite_number(), Field::required())
    .field("thermal_power_w", finite_number(), Field::required().gt(0))
    .field("electric_power_w", finite_number(), Field::required().gt(0))
    .field("point_id", identifier(), Field::required())
    .field("source", identifier(), Field::required())
    .field("quality_flags", str_tuple(), Field::default(empty_tuple()))
    .model_validator(
        "require_named_source",
        after(models::HeatPumpOperatingPoint::require_named_source),
    )
    .build()
);

class!(
    /// `HeatPumpProvenance`.
    heat_pump_provenance,
    heat_pump_model(
        "HeatPumpProvenance",
        "Declared evidence and rating limitations, not an automatic verification."
    )
    .field("source", identifier(), Field::required())
    .field("quality", literal(&PROVENANCE_QUALITIES), Field::required())
    .field(
        "source_sha256",
        Type::optional(Type::Str),
        Field::default(Value::None).pattern("^[a-f0-9]{64}$"),
    )
    .field(
        "electric_power_basis",
        literal(&ELECTRIC_POWER_BASES),
        Field::default("unspecified"),
    )
    .field("assumptions", str_tuple(), Field::default(empty_tuple()))
    .build()
);

class!(
    /// `HeatPumpProfile` with `validate_maps`.
    heat_pump_profile,
    heat_pump_model(
        "HeatPumpProfile",
        "Separate COP, maximum heat and optional minimum modulation maps.\n\n\
         Points are linearly interpolated along outdoor-temperature slices, then\n\
         between delivery-temperature slices. Missing points are never fabricated.\n\
         A single delivery slice supports only that delivery temperature. Separate\n\
         minimum/maximum maps may have different sample coordinates."
    )
    .field("profile_id", identifier(), Field::required())
    .field("heat_pump_type", literal(&HEAT_PUMP_TYPES), Field::required())
    .field(
        "cop_points",
        Type::tuple_of(Type::Model(Arc::clone(heat_pump_cop_point()))),
        Field::default(empty_tuple()).max_length(2048).description(
            "COP map used only without operating_points. Ignored for profiles with operating \
             points.",
        ),
    )
    .field(
        "thermal_max_points",
        Type::tuple_of(Type::Model(Arc::clone(heat_pump_capacity_point()))),
        Field::required().min_length(1).max_length(2048),
    )
    .field(
        "thermal_min_points",
        Type::tuple_of(Type::Model(Arc::clone(heat_pump_capacity_point()))),
        Field::default(empty_tuple()).max_length(2048),
    )
    .field(
        "cop_includes_defrost",
        Type::optional(Type::Bool),
        Field::default(Value::None).strict(true),
    )
    .field(
        "provenance",
        Type::Model(Arc::clone(heat_pump_provenance())),
        Field::required(),
    )
    .field(
        "operating_points",
        Type::tuple_of(Type::Model(Arc::clone(heat_pump_operating_point()))),
        Field::default(empty_tuple()).max_length(2048),
    )
    .field(
        "operating_point_interpolation",
        literal(&OPERATING_POINT_INTERPOLATIONS),
        Field::default("exact"),
    )
    .field(
        "minimum_operating_outdoor_temperature_c",
        optional_finite_number(),
        Field::default(Value::None),
    )
    .field(
        "maximum_operating_outdoor_temperature_c",
        optional_finite_number(),
        Field::default(Value::None),
    )
    .model_validator(
        "validate_maps",
        after(models::HeatPumpProfile::validate_maps),
    )
    .build()
);

class!(
    /// `HeatPumpDefrostSettings` with `validate_frost_ramps`.
    heat_pump_defrost_settings,
    heat_pump_model(
        "HeatPumpDefrostSettings",
        "Opt-in defrost correction; unknown COP test basis requires explicit consent.\n\n\
         If COP already includes defrost, it is never penalized a second time. No\n\
         cycling penalty, minimum-power estimate or capacity derating is invented.\n\
         ``frost_physics`` needs the relative humidity forecast; without it nothing is added."
    )
    .field(
        "mode",
        literal(&DEFROST_MODES),
        Field::default("off").description(
            "off: no defrost correction. html_heuristic: static COP penalty of an HTML sizing \
             tool (fixed-COP path only). frost_physics: expected defrosts per run hour \
             lambda = lambda0 * frost zone(T) * humidity gate(RH); adds lambda * E as \
             electricity on both planning paths (operating points and fixed COP).",
        ),
    )
    .field(
        "allow_unknown_cop_basis",
        Type::Bool,
        Field::default(false).strict(true),
    )
    .field(
        "frost_rate_per_run_hour",
        finite_number(),
        Field::default(0.58).ge(0).description(
            "frost_physics lambda0: defrosts per run hour inside the frost zone at saturated \
             air. Default from one split air conditioner (452 defrosts, 3.5 winters).",
        ),
    )
    .field(
        "frost_zone_full_below_c",
        finite_number(),
        Field::default(1.0)
            .description("Outdoor temperature below which the frost zone is complete [°C]."),
    )
    .field(
        "frost_zone_end_c",
        finite_number(),
        Field::default(5.0).description(
            "Outdoor temperature from which no frost forms [°C]; the zone falls linearly \
             between frost_zone_full_below_c and this value.",
        ),
    )
    .field(
        "frost_humidity_gate_start_percent",
        finite_number(),
        Field::default(80.0)
            .ge(0)
            .le(100)
            .description("Relative humidity below which no frost forms [%]."),
    )
    .field(
        "frost_humidity_gate_full_percent",
        finite_number(),
        Field::default(100.0).ge(0).le(100).description(
            "Relative humidity at which the full rate applies [%]; linear from \
             frost_humidity_gate_start_percent.",
        ),
    )
    .field(
        "frost_energy_per_defrost_kwh",
        optional_finite_number(),
        Field::default(Value::None).gt(0).description(
            "frost_physics E: extra electricity per defrost [kWh]; the heat output stays \
             unchanged. None: 0.08 kWh per kW of the largest heat of the profile. A split air \
             conditioner measured 0.29 kWh.",
        ),
    )
    .model_validator(
        "validate_frost_ramps",
        after(models::HeatPumpDefrostSettings::validate_frost_ramps),
    )
    .build()
);

class!(
    /// `HeatPumpPerformance`.
    heat_pump_performance,
    heat_pump_model(
        "HeatPumpPerformance",
        "Evaluated rating, including diagnostic clamped values outside support.\n\n\
         ``supported`` refers to interpolation coordinates, not manufacturer or field\n\
         validation. A planner must reject unsupported ratings. Electrical bounds\n\
         divide the thermal bounds by the same COP; without a part-load COP map this\n\
         is a constant-COP approximation, explicitly flagged."
    )
    .field("cop", finite_number(), Field::required().gt(0))
    .field(
        "min_electric_power_w",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .field("max_electric_power_w", finite_number(), Field::required().ge(0))
    .field(
        "min_thermal_power_w",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .field("max_thermal_power_w", finite_number(), Field::required().ge(0))
    .field("supported", Type::Bool, Field::required())
    .field("quality_flags", str_tuple(), Field::required())
    .field(
        "dew_point_c",
        optional_finite_number(),
        Field::default(Value::None)
    )
    .field(
        "estimated_evaporator_temperature_c",
        optional_finite_number(),
        Field::default(Value::None),
    )
    .field(
        "defrost_multiplier",
        finite_number(),
        Field::default(1.0).gt(0).le(1)
    )
    .field(
        "defrost_rate_per_hour",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .build()
);

class!(
    /// `HeatPumpElectricalSettings` with `require_explicit_electrical_boundary`.
    heat_pump_electrical_settings,
    heat_pump_model(
        "HeatPumpElectricalSettings",
        "Optional electrical consumption outside the supplied COP system boundary.\n\n\
         ``None`` means unknown or not modelled, whereas an explicit zero declares\n\
         no additional consumption. Positive values require an explicit boundary\n\
         declaration to avoid adding a pump, fan or transient twice. Startup energy\n\
         is additional electrical energy per OFF-to-ON transition, not heat output\n\
         and not a generic COP reduction. Standby here is a continuous electronics\n\
         load in both ON and OFF states; running auxiliaries are additional ON load."
    )
    .field(
        "standby_power_w",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .field(
        "running_auxiliary_power_w",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .field(
        "startup_energy_wh",
        optional_finite_number(),
        Field::default(Value::None).ge(0),
    )
    .field(
        "startup_warmup_seconds",
        optional_finite_number(),
        Field::default(Value::None).ge(0).le(900),
    )
    .field(
        "extras_are_outside_cop",
        Type::Bool,
        Field::default(false).strict(true),
    )
    .model_validator(
        "require_explicit_electrical_boundary",
        after(models::HeatPumpElectricalSettings::require_explicit_electrical_boundary),
    )
    .build()
);

class!(
    /// `HeatPumpElectricalBreakdown`.
    heat_pump_electrical_breakdown,
    heat_pump_model(
        "HeatPumpElectricalBreakdown",
        "Interval electricity with explicit, separately auditable components."
    )
    .field("base_energy_wh", finite_number(), Field::required().ge(0))
    .field("standby_energy_wh", finite_number(), Field::required().ge(0))
    .field("auxiliary_energy_wh", finite_number(), Field::required().ge(0))
    .field("startup_energy_wh", finite_number(), Field::required().ge(0))
    .field("total_energy_wh", finite_number(), Field::required().ge(0))
    .field("mean_electric_power_w", finite_number(), Field::required().ge(0))
    .field("started", Type::Bool, Field::required())
    .field("quality_flags", str_tuple(), Field::required())
    .build()
);

class!(
    /// `HeatPumpThermalEstimate`.
    heat_pump_thermal_estimate,
    heat_pump_model(
        "HeatPumpThermalEstimate",
        "Heat inferred from an electrical snapshot, never a heat-meter sample."
    )
    .field("thermal_power_w", finite_number(), Field::required().ge(0))
    .field(
        "estimated",
        Type::Literal(vec![Value::Bool(true)]),
        Field::default(true)
    )
    .field("quality_flags", str_tuple(), Field::required())
    .build()
);

class!(
    /// `WaterHeatingCurve` with `require_ordered_curve`.
    water_heating_curve,
    heat_pump_model(
        "WaterHeatingCurve",
        "Explicit linear water-flow curve at a declared reference room target.\n\n\
         At design outdoor temperature the uncorrected curve reaches maximum flow;\n\
         at the heating limit it reaches minimum flow. A configured target correction\n\
         shifts flow by ``gain * (room_target - reference_room_target)`` before the\n\
         final min/max clamp. No room-feedback gain or adaptive calibration is\n\
         inferred. This curve is not an air-to-air appliance temperature command."
    )
    .field("design_outdoor_temperature_c", finite_number(), Field::required())
    .field(
        "heating_limit_outdoor_temperature_c",
        finite_number(),
        Field::required()
    )
    .field("min_flow_temperature_c", finite_number(), Field::required())
    .field("max_flow_temperature_c", finite_number(), Field::required())
    .field("reference_room_temperature_c", finite_number(), Field::required())
    .field(
        "room_target_correction_gain",
        finite_number(),
        Field::required().ge(0)
    )
    .model_validator(
        "require_ordered_curve",
        after(models::WaterHeatingCurve::require_ordered_curve),
    )
    .build()
);

class!(
    /// `WaterHeatingCurveResult`.
    water_heating_curve_result,
    heat_pump_model(
        "WaterHeatingCurveResult",
        "Bounded delivery rating and diagnostic heating-limit request.\n\n\
         ``heating_requested`` describes only the outdoor heating threshold. It must\n\
         not veto cold-room recovery, hot-water preparation or a manual request.\n\
         Actual room dynamics and upper comfort limits remain the planner's task."
    )
    .field("flow_temperature_c", finite_number(), Field::required())
    .field("unbounded_flow_temperature_c", finite_number(), Field::required())
    .field("heating_requested", Type::Bool, Field::required())
    .field("quality_flags", str_tuple(), Field::required())
    .build()
);

/// The classes of the module in the order of its source.
#[must_use]
pub fn all() -> [&'static Arc<ModelClass>; 12] {
    [
        heat_pump_cop_point(),
        heat_pump_capacity_point(),
        heat_pump_operating_point(),
        heat_pump_provenance(),
        heat_pump_profile(),
        heat_pump_defrost_settings(),
        heat_pump_performance(),
        heat_pump_electrical_settings(),
        heat_pump_electrical_breakdown(),
        heat_pump_thermal_estimate(),
        water_heating_curve(),
        water_heating_curve_result(),
    ]
}
