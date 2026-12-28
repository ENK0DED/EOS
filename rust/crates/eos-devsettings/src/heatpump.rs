//! The models of `devices/heatpump.py` that the heat source settings nest:
//! `HeatPumpConfiguration` validates a custom profile, the defrost and electrical settings
//! and the heating curve with them.
//!
//! `devices/heatpump.py` is not part of `devices/settings/`: only its configuration models
//! are declared here, with their validators. Its evaluation functions, the result models
//! (`HeatPumpPerformance`, `HeatPumpElectricalBreakdown`, `HeatPumpThermalEstimate`,
//! `WaterHeatingCurveResult`) and the preset catalog (`_read_catalog`,
//! `get_heat_pump_preset`, which read the packaged JSON files) are not ported; the settings
//! read the catalog through [`HeatPumpPresets`].

use std::sync::Arc;

use eos_pydantic::schema::{Config, Extra, Field, Meta, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{ModelInstance, PyErrorValue, Value};

use crate::common::{
    field, float_of, is_blank, model_after, settings_base_config, settings_base_with, value_error,
};

/// `HeatPumpPresetId`: the identifiers of the preset catalog.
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

/// `get_heat_pump_preset` of `devices/heatpump.py`: the catalog profile of a preset.
pub trait HeatPumpPresets: Send + Sync {
    /// The validated `HeatPumpProfile` of the preset: `_read_catalog()[preset_id]`.
    ///
    /// The preset is the value the configuration holds; an instance built without
    /// validation (`model_construct`) can hold any type. Python reads the catalog first and
    /// then looks the value up in a dict of str keys: an implementation returns the error of
    /// reading the catalog, else the profile of a str (or str enum) key, else
    /// [`missing_preset`] of the value.
    ///
    /// # Errors
    ///
    /// The exception of reading the catalog, or [`missing_preset`].
    fn get_heat_pump_preset(&self, preset_id: &Value) -> Result<Value, PyErrorValue>;
}

/// The error of `get_heat_pump_preset` for a value that is no key of the catalog:
/// `TypeError("unhashable type: ...")` for a value a dict cannot look up, else the
/// `ValueError("Unknown heat-pump preset: {preset_id}")` of the `KeyError`.
#[must_use]
pub fn missing_preset(preset_id: &Value) -> PyErrorValue {
    match unhashable(preset_id) {
        Some(type_name) => PyErrorValue {
            class: "TypeError".into(),
            message: format!("unhashable type: '{type_name}'"),
        },
        None => PyErrorValue {
            class: "ValueError".into(),
            message: format!("Unknown heat-pump preset: {}", preset_id.str()),
        },
    }
}

/// The type name `hash()` refuses in a value: a list, dict or set, a model that is not
/// frozen, also inside a tuple.
fn unhashable(value: &Value) -> Option<String> {
    match value {
        Value::List(_) | Value::Dict(_) | Value::Set(_) => Some(value.type_name()),
        Value::Model(model) if !model.class.config.frozen => Some(value.type_name()),
        Value::Tuple(items) => items.iter().find_map(unhashable),
        _ => None,
    }
}

/// `Literal[...]` of texts.
#[must_use]
pub fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|value| Value::from(*value)).collect())
}

/// `HeatPumpModel.model_config` over `PydanticBaseModel`'s: `extra="forbid"`,
/// `frozen=True`, `allow_inf_nan=False`.
#[must_use]
pub fn heat_pump_config() -> Config {
    Config {
        extra: Extra::Forbid,
        frozen: true,
        allow_inf_nan: false,
        ..settings_base_config()
    }
}

fn heat_pump_model(name: &str) -> ModelBuilder {
    settings_base_with(name, heat_pump_config())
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

/// `Identifier = Annotated[str, StringConstraints(strict=True, min_length=1,
/// strip_whitespace=False)]`.
#[must_use]
pub fn identifier() -> Type {
    Type::annotated(
        Type::Str,
        Meta::string_constraints(Some(true), Some(1), None, None, Some(false)),
    )
}

fn text(model: &ModelInstance, name: &str) -> String {
    field(model, name)
        .as_str_like()
        .unwrap_or_default()
        .to_owned()
}

fn number(model: &ModelInstance, name: &str) -> f64 {
    float_of(field(model, name)).unwrap_or(f64::NAN)
}

fn items<'a>(model: &'a ModelInstance, name: &str) -> &'a [Value] {
    match field(model, name) {
        Value::Tuple(items) | Value::List(items) => items,
        _ => &[],
    }
}

fn point(value: &Value) -> Option<&ModelInstance> {
    match value {
        Value::Model(model) => Some(model),
        _ => None,
    }
}

/// `HeatPumpCOPPoint`.
#[must_use]
pub fn heat_pump_cop_point() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_cop_point))
}

/// Declares the class of [`heat_pump_cop_point`], once per process.
fn build_heat_pump_cop_point() -> Arc<ModelClass> {
    heat_pump_model("HeatPumpCOPPoint")
        .field("outdoor_temperature_c", finite_number(), Field::required())
        .field("delivery_temperature_c", finite_number(), Field::required())
        .field("cop", finite_number(), Field::required().gt(0))
        .build()
}

/// `HeatPumpCapacityPoint`.
#[must_use]
pub fn heat_pump_capacity_point() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_capacity_point))
}

/// Declares the class of [`heat_pump_capacity_point`], once per process.
fn build_heat_pump_capacity_point() -> Arc<ModelClass> {
    heat_pump_model("HeatPumpCapacityPoint")
        .field("outdoor_temperature_c", finite_number(), Field::required())
        .field("delivery_temperature_c", finite_number(), Field::required())
        .field("thermal_power_w", finite_number(), Field::required().ge(0))
        .build()
}

/// `HeatPumpOperatingPoint` with `require_named_source`.
#[must_use]
pub fn heat_pump_operating_point() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_operating_point))
}

/// Declares the class of [`heat_pump_operating_point`], once per process.
fn build_heat_pump_operating_point() -> Arc<ModelClass> {
    heat_pump_model("HeatPumpOperatingPoint")
        .field("outdoor_temperature_c", finite_number(), Field::required())
        .field("delivery_temperature_c", finite_number(), Field::required())
        .field("thermal_power_w", finite_number(), Field::required().gt(0))
        .field("electric_power_w", finite_number(), Field::required().gt(0))
        .field("point_id", identifier(), Field::required())
        .field("source", identifier(), Field::required())
        .field(
            "quality_flags",
            Type::tuple_of(Type::Str),
            Field::default(Value::Tuple(Vec::new())),
        )
        .model_validator(
            "require_named_source",
            model_after(|model| {
                if is_blank(&text(model, "point_id")) || is_blank(&text(model, "source")) {
                    return Err(value_error(
                        "Operating-point ID and source must not be blank",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `HeatPumpProvenance`.
#[must_use]
pub fn heat_pump_provenance() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_provenance))
}

/// Declares the class of [`heat_pump_provenance`], once per process.
fn build_heat_pump_provenance() -> Arc<ModelClass> {
    heat_pump_model("HeatPumpProvenance")
        .field("source", identifier(), Field::required())
        .field(
            "quality",
            literal(&[
                "unverified_html",
                "user_supplied",
                "manufacturer_documented",
                "measured",
            ]),
            Field::required(),
        )
        .field(
            "source_sha256",
            Type::optional(Type::Str),
            Field::default(Value::None).pattern("^[a-f0-9]{64}$"),
        )
        .field(
            "electric_power_basis",
            literal(&["total_system", "compressor_only", "unspecified"]),
            Field::default("unspecified"),
        )
        .field(
            "assumptions",
            Type::tuple_of(Type::Str),
            Field::default(Value::Tuple(Vec::new())),
        )
        .build()
}

/// The `(delivery_temperature_c, outdoor_temperature_c)` of a map point.
fn coordinates(point: &ModelInstance) -> (f64, f64) {
    (
        number(point, "delivery_temperature_c"),
        number(point, "outdoor_temperature_c"),
    )
}

/// `len(set(coordinates)) != len(coordinates)` of finite floats (`-0.0 == 0.0` as in a
/// Python set).
fn has_duplicates<T: PartialEq>(values: &[T]) -> bool {
    values
        .iter()
        .enumerate()
        .any(|(index, value)| values[..index].contains(value))
}

/// `HeatPumpProfile.validate_maps`.
fn validate_maps(model: &ModelInstance) -> Result<(), eos_pydantic::validate::FnError> {
    let provenance_source = point(field(model, "provenance"))
        .map(|provenance| text(provenance, "source"))
        .unwrap_or_default();
    if is_blank(&text(model, "profile_id")) || is_blank(&provenance_source) {
        return Err(value_error(
            "Profile identifiers and sources must not be blank",
        ));
    }
    let points_of = |name: &str| -> Vec<&ModelInstance> {
        items(model, name).iter().filter_map(point).collect()
    };
    let cop_points = points_of("cop_points");
    let operating_points = points_of("operating_points");
    if cop_points.is_empty() && operating_points.is_empty() {
        return Err(value_error(
            "Heat pump profile requires cop_points or operating_points",
        ));
    }
    let thermal_min_points = points_of("thermal_min_points");
    let thermal_max_points = points_of("thermal_max_points");
    for points in [&cop_points, &thermal_min_points, &thermal_max_points] {
        let coordinates: Vec<(f64, f64)> = points.iter().map(|p| coordinates(p)).collect();
        if has_duplicates(&coordinates) {
            return Err(value_error(
                "Performance maps must not contain duplicate coordinates",
            ));
        }
    }
    // maxima = {coordinates: thermal_power_w}: the last point of equal coordinates wins.
    for min_point in &thermal_min_points {
        let key = coordinates(min_point);
        let maximum = thermal_max_points
            .iter()
            .rev()
            .find(|max_point| coordinates(max_point) == key)
            .map(|max_point| number(max_point, "thermal_power_w"));
        if let Some(maximum) = maximum
            && number(min_point, "thermal_power_w") > maximum
        {
            return Err(value_error(
                "Minimum thermal power must not exceed maximum thermal power",
            ));
        }
    }
    let operating_coordinates: Vec<(f64, f64, f64)> = operating_points
        .iter()
        .map(|p| {
            let (delivery, outdoor) = coordinates(p);
            (delivery, outdoor, number(p, "thermal_power_w"))
        })
        .collect();
    if has_duplicates(&operating_coordinates) {
        return Err(value_error(
            "Operating maps must not contain duplicate heat-load coordinates",
        ));
    }
    // slices: dict of the coordinates in insertion order.
    let mut slices: Vec<((f64, f64), Vec<&ModelInstance>)> = Vec::new();
    for operating_point in &operating_points {
        let key = coordinates(operating_point);
        match slices.iter_mut().find(|(slice_key, _)| *slice_key == key) {
            Some((_, slice)) => slice.push(operating_point),
            None => slices.push((key, vec![operating_point])),
        }
    }
    for (_, mut ordered) in slices {
        // sorted(key=thermal_power_w): the points of one slice in thermal-power order. Ties
        // cannot arise, thermal power is positive and duplicate coordinates are refused above.
        ordered.sort_by(|a, b| {
            number(a, "thermal_power_w")
                .partial_cmp(&number(b, "thermal_power_w"))
                .unwrap_or(std::cmp::Ordering::Equal)
        });
        if ordered
            .windows(2)
            .any(|pair| number(pair[0], "electric_power_w") > number(pair[1], "electric_power_w"))
        {
            return Err(value_error(
                "Electrical power must be nondecreasing along an operating slice",
            ));
        }
    }
    let minimum = float_of(field(model, "minimum_operating_outdoor_temperature_c"));
    let maximum = float_of(field(model, "maximum_operating_outdoor_temperature_c"));
    if let (Some(minimum), Some(maximum)) = (minimum, maximum)
        && minimum > maximum
    {
        return Err(value_error(
            "Minimum operating outdoor temperature must not exceed maximum",
        ));
    }
    Ok(())
}

/// `HeatPumpProfile` with `validate_maps`.
#[must_use]
pub fn heat_pump_profile() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_profile))
}

/// Declares the class of [`heat_pump_profile`], once per process.
fn build_heat_pump_profile() -> Arc<ModelClass> {
    let points = |class: &Arc<ModelClass>| Type::tuple_of(Type::Model(Arc::clone(class)));
    let cop_point = heat_pump_cop_point();
    let capacity_point = heat_pump_capacity_point();
    heat_pump_model("HeatPumpProfile")
        .field("profile_id", identifier(), Field::required())
        .field(
            "heat_pump_type",
            literal(&[
                "air_to_water",
                "air_to_air",
                "brine_to_water",
                "water_to_water",
                "brine_to_air",
                "water_to_air",
            ]),
            Field::required(),
        )
        .field(
            "cop_points",
            points(&cop_point),
            Field::default(Value::Tuple(Vec::new()))
                .max_length(2048)
                .description(
                    "COP map used only without operating_points. Ignored for profiles with \
                     operating points.",
                ),
        )
        .field(
            "thermal_max_points",
            points(&capacity_point),
            Field::required().min_length(1).max_length(2048),
        )
        .field(
            "thermal_min_points",
            points(&capacity_point),
            Field::default(Value::Tuple(Vec::new())).max_length(2048),
        )
        .field(
            "cop_includes_defrost",
            Type::optional(Type::Bool),
            Field::default(Value::None).strict(true),
        )
        .field(
            "provenance",
            Type::Model(heat_pump_provenance()),
            Field::required(),
        )
        .field(
            "operating_points",
            points(&heat_pump_operating_point()),
            Field::default(Value::Tuple(Vec::new())).max_length(2048),
        )
        .field(
            "operating_point_interpolation",
            literal(&["exact", "linear_common_heat"]),
            Field::default("exact"),
        )
        .field(
            "minimum_operating_outdoor_temperature_c",
            Type::optional(finite_number()),
            Field::default(Value::None),
        )
        .field(
            "maximum_operating_outdoor_temperature_c",
            Type::optional(finite_number()),
            Field::default(Value::None),
        )
        .model_validator("validate_maps", model_after(validate_maps))
        .build()
}

/// `HeatPumpDefrostSettings` with `validate_frost_ramps`.
#[must_use]
pub fn heat_pump_defrost_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_defrost_settings))
}

/// Declares the class of [`heat_pump_defrost_settings`], once per process.
fn build_heat_pump_defrost_settings() -> Arc<ModelClass> {
    heat_pump_model("HeatPumpDefrostSettings")
        .field(
            "mode",
            literal(&["off", "html_heuristic", "frost_physics"]),
            Field::default("off").description(
                "off: no defrost correction. html_heuristic: static COP penalty of an HTML \
                 sizing tool (fixed-COP path only). frost_physics: expected defrosts per run \
                 hour lambda = lambda0 * frost zone(T) * humidity gate(RH); adds lambda * E as \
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
                "frost_physics lambda0: defrosts per run hour inside the frost zone at \
                 saturated air. Default from one split air conditioner (452 defrosts, 3.5 \
                 winters).",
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
            Type::optional(finite_number()),
            Field::default(Value::None).gt(0).description(
                "frost_physics E: extra electricity per defrost [kWh]; the heat output stays \
                 unchanged. None: 0.08 kWh per kW of the largest heat of the profile. A split \
                 air conditioner measured 0.29 kWh.",
            ),
        )
        .model_validator(
            "validate_frost_ramps",
            model_after(|model| {
                if number(model, "frost_zone_end_c") <= number(model, "frost_zone_full_below_c") {
                    return Err(value_error(
                        "frost_zone_end_c must exceed frost_zone_full_below_c",
                    ));
                }
                if number(model, "frost_humidity_gate_full_percent")
                    <= number(model, "frost_humidity_gate_start_percent")
                {
                    return Err(value_error(
                        "frost_humidity_gate_full_percent must exceed \
                         frost_humidity_gate_start_percent",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// The fields of `HeatPumpElectricalSettings` that add electricity.
const ELECTRICAL_ADDITIONS: [&str; 4] = [
    "standby_power_w",
    "running_auxiliary_power_w",
    "startup_energy_wh",
    "startup_warmup_seconds",
];

/// `HeatPumpElectricalSettings` with `require_explicit_electrical_boundary`.
#[must_use]
pub fn heat_pump_electrical_settings() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_heat_pump_electrical_settings))
}

/// Declares the class of [`heat_pump_electrical_settings`], once per process.
fn build_heat_pump_electrical_settings() -> Arc<ModelClass> {
    let nonnegative = || Field::default(Value::None).ge(0);
    heat_pump_model("HeatPumpElectricalSettings")
        .field(
            "standby_power_w",
            Type::optional(finite_number()),
            nonnegative(),
        )
        .field(
            "running_auxiliary_power_w",
            Type::optional(finite_number()),
            nonnegative(),
        )
        .field(
            "startup_energy_wh",
            Type::optional(finite_number()),
            nonnegative(),
        )
        .field(
            "startup_warmup_seconds",
            Type::optional(finite_number()),
            nonnegative().le(900),
        )
        .field(
            "extras_are_outside_cop",
            Type::Bool,
            Field::default(false).strict(true),
        )
        .model_validator(
            "require_explicit_electrical_boundary",
            model_after(|model| {
                let outside = matches!(field(model, "extras_are_outside_cop"), Value::Bool(true));
                let positive = ELECTRICAL_ADDITIONS
                    .iter()
                    .any(|name| float_of(field(model, name)).is_some_and(|value| value > 0.0));
                if !outside && positive {
                    return Err(value_error(
                        "Additional electricity must be explicitly outside the COP boundary",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `HeatPumpElectricalSettings.startup_modelled`: any startup loss configured.
#[must_use]
pub fn startup_modelled(electrical: &ModelInstance) -> bool {
    let value = |name: &str| float_of(field(electrical, name)).unwrap_or(0.0);
    value("startup_energy_wh") > 0.0 || value("startup_warmup_seconds") > 0.0
}

/// `WaterHeatingCurve` with `require_ordered_curve`.
#[must_use]
pub fn water_heating_curve() -> Arc<ModelClass> {
    static CLASS: std::sync::OnceLock<Arc<ModelClass>> = std::sync::OnceLock::new();
    std::sync::Arc::clone(CLASS.get_or_init(build_water_heating_curve))
}

/// Declares the class of [`water_heating_curve`], once per process.
fn build_water_heating_curve() -> Arc<ModelClass> {
    heat_pump_model("WaterHeatingCurve")
        .field(
            "design_outdoor_temperature_c",
            finite_number(),
            Field::required(),
        )
        .field(
            "heating_limit_outdoor_temperature_c",
            finite_number(),
            Field::required(),
        )
        .field("min_flow_temperature_c", finite_number(), Field::required())
        .field("max_flow_temperature_c", finite_number(), Field::required())
        .field(
            "reference_room_temperature_c",
            finite_number(),
            Field::required(),
        )
        .field(
            "room_target_correction_gain",
            finite_number(),
            Field::required().ge(0),
        )
        .model_validator(
            "require_ordered_curve",
            model_after(|model| {
                if number(model, "design_outdoor_temperature_c")
                    >= number(model, "heating_limit_outdoor_temperature_c")
                {
                    return Err(value_error(
                        "Design outdoor temperature must be below the heating limit",
                    ));
                }
                if number(model, "min_flow_temperature_c") > number(model, "max_flow_temperature_c")
                {
                    return Err(value_error(
                        "Minimum flow temperature must not exceed maximum",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}
