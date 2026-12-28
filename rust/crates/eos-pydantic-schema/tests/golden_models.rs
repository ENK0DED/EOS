//! Replays the golden cases of `parity/targets/pydanticschemamodels.py`: the JSON Schema of
//! the date-free models of EOS. The declarations are copies of those of
//! `crates/eos-pydantic/tests/golden_models.rs`, which states them line by line as their
//! Python classes declare them; the registry adds what Python knows of each class.

mod common;

use std::sync::{Arc, OnceLock};

use common::{definitions_outcome, outcome};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{
    Config, Extra, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass, ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};
use eos_pydantic_schema::fastapi::ApiField;
use eos_pydantic_schema::{
    ClassInfo, Json, Mode, Object, Options, Registry, model_json_schema, models_json_schema,
};

// --------------------------------------------------------------------------------------
// Helpers of the validators
// --------------------------------------------------------------------------------------

/// `str.strip()` of Python: Unicode white space and the separators `\x1c` to `\x1f`.
fn py_strip(text: &str) -> &str {
    text.trim_matches(|c: char| c.is_whitespace() || ('\x1c'..='\x1f').contains(&c))
}

fn attr<'a>(model: &'a Value, name: &str) -> &'a Value {
    match model {
        Value::Model(model) => model.get(name).expect("a field"),
        other => panic!("not a model: {}", other.repr()),
    }
}

fn text(value: &Value) -> &str {
    value.as_str_like().expect("a str")
}

fn float(value: &Value) -> f64 {
    match value {
        Value::Float(float) => *float,
        Value::Int(int) => int.to_f64().expect("a small int"),
        other => panic!("not a float: {}", other.repr()),
    }
}

fn items(value: &Value) -> &[Value] {
    match value {
        Value::List(items) | Value::Tuple(items) => items,
        other => panic!("not a sequence: {}", other.repr()),
    }
}

fn floats(value: &Value) -> Vec<f64> {
    items(value).iter().map(float).collect()
}

fn after(
    func: impl Fn(&Value) -> Result<Value, FnError> + Send + Sync + 'static,
) -> FieldValidatorFn {
    FieldValidatorFn::After(Arc::new(move |value, _| func(value)))
}

fn model_after(
    func: impl Fn(&Value) -> Result<(), FnError> + Send + Sync + 'static,
) -> ModelValidatorFn {
    ModelValidatorFn::After(Arc::new(move |model, _| {
        func(model).map(|()| model.clone())
    }))
}

fn value_error(message: &str) -> FnError {
    FnError::Value(message.to_owned())
}

/// `{"description": ..., "examples": [...]}` of `json_schema_extra`.
fn extra(description: &str, examples: Option<Vec<Value>>) -> Value {
    let mut pairs = vec![("description".to_owned(), Value::from(description))];
    if let Some(examples) = examples {
        pairs.push(("examples".to_owned(), Value::List(examples)));
    }
    Value::Dict(Dict::from_str_pairs(pairs))
}

fn str_dict(pairs: &[(&str, Value)]) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .iter()
            .map(|(key, value)| ((*key).to_owned(), value.clone()))
            .collect(),
    ))
}

fn floats_value(values: &[f64]) -> Value {
    Value::List(values.iter().map(|v| Value::Float(*v)).collect())
}

fn literal(values: &[&str]) -> Type {
    Type::Literal(values.iter().map(|v| Value::from(*v)).collect())
}

// --------------------------------------------------------------------------------------
// Shared bases and annotated types
// --------------------------------------------------------------------------------------

/// `akkudoktoreos/core/pydantic.py:PydanticBaseModel.model_config`.
fn pydantic_base_config() -> Config {
    Config {
        arbitrary_types_allowed: true,
        use_enum_values: true,
        validate_assignment: true,
        ..Config::default()
    }
}

/// `PydanticBaseModel._uuid = PrivateAttr(default_factory=lambda: str(uuid.uuid4()))`: a
/// random UUID that no case records.
fn with_uuid(builder: ModelBuilder) -> ModelBuilder {
    builder.private_attr("_uuid", || {
        Value::from("00000000-0000-4000-8000-000000000000")
    })
}

/// `akkudoktoreos/thermal/thermalmodels.py:ThermalModel.model_config`.
fn thermal_config() -> Config {
    Config {
        extra: Extra::Forbid,
        allow_inf_nan: false,
        frozen: true,
        ..Config::default()
    }
}

/// `devices/heatpump.py:HeatPumpModel.model_config` over `PydanticBaseModel`'s.
fn heat_pump_config() -> Config {
    Config {
        extra: Extra::Forbid,
        frozen: true,
        allow_inf_nan: false,
        ..pydantic_base_config()
    }
}

/// `FiniteNumber = Annotated[float, Field(strict=True, allow_inf_nan=False)]`.
fn finite_number() -> Type {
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

/// `Positive` (`ge=None, gt=0`) and `Nonnegative` (`ge=0`) of `thermaldistribution.py`.
///
/// The bounds are the `int` 0 of Python: the schema states `0`, not `0.0` (the copy in
/// `eos-pydantic`'s tests states a float, which validates alike).
fn bounded_float(gt: Option<i64>, ge: Option<i64>) -> Type {
    let mut metadata = vec![Meta::Strict(true)];
    if let Some(gt) = gt {
        metadata.push(Meta::Gt(Value::from(gt)));
    }
    if let Some(ge) = ge {
        metadata.push(Meta::Ge(Value::from(ge)));
    }
    metadata.push(Meta::General {
        pattern: None,
        strip_whitespace: None,
        allow_inf_nan: Some(false),
    });
    Type::annotated(Type::Float, metadata)
}

/// `devices/heatpump.py:Identifier`.
fn identifier() -> Type {
    Type::annotated(
        Type::Str,
        Meta::string_constraints(Some(true), Some(1), None, None, Some(false)),
    )
}

/// `thermal/thermalmodels.py:NonemptyText` with `_require_nonblank`.
fn nonempty_text() -> Type {
    let mut metadata = Meta::string_constraints(Some(true), Some(1), None, None, None);
    metadata.push(Meta::after("_require_nonblank", |value| {
        if py_strip(text(value)).is_empty() {
            return Err(value_error(
                "Thermal identifiers and sources must not be blank",
            ));
        }
        Ok(value.clone())
    }));
    Type::annotated(Type::Str, metadata)
}

// --------------------------------------------------------------------------------------
// The models
// --------------------------------------------------------------------------------------

/// `server/dash/dashsettings.py:EOSdashPlanSettings`.
fn eosdash_plan_settings() -> Arc<ModelClass> {
    // HexColor, Alias and LineWidth of the module.
    let hex_color = || {
        Type::annotated(
            Type::Str,
            Meta::string_constraints(None, None, None, Some("^#[0-9A-Fa-f]{6}$"), None),
        )
    };
    let alias = || {
        Type::annotated(
            Type::Str,
            Meta::string_constraints(None, Some(1), Some(32), None, Some(true)),
        )
    };
    let line_width = Type::annotated(
        Type::Int,
        vec![Meta::Ge(Value::from(1)), Meta::Le(Value::from(5))],
    );
    let empty = || Value::Dict(Dict::new());
    let dict_field = |description: &str, example: Value| {
        Field::factory("dict", empty).json_schema_extra(extra(description, Some(vec![example])))
    };
    with_uuid(declare("EOSdashPlanSettings").config(pydantic_base_config()))
        .field(
            "visible",
            Type::dict(Type::Str, Type::Bool),
            dict_field(
                "Visibility of solution chart columns and commands.",
                str_dict(&[("grid_feedin_energy_wh", Value::Bool(false))]),
            ),
        )
        .field(
            "alias",
            Type::dict(Type::Str, alias()),
            dict_field(
                "Display names of solution chart columns and commands.",
                str_dict(&[("mode_SELF_CONSUMPTION", Value::from("Self consumption"))]),
            ),
        )
        .field(
            "color",
            Type::dict(Type::Str, hex_color()),
            dict_field(
                "Colors of solution chart columns and commands (#RRGGBB).",
                str_dict(&[("battery1_soc_factor", Value::from("#DAA520"))]),
            ),
        )
        .field(
            "style",
            Type::dict(Type::Str, literal(&["line", "bar"])),
            dict_field(
                "Chart type of solution chart columns and commands.",
                str_dict(&[("pvforecast_ac_energy_wh", Value::from("bar"))]),
            ),
        )
        .field(
            "width",
            Type::dict(Type::Str, line_width),
            dict_field(
                "Line width (1..5) of solution chart columns and commands.",
                str_dict(&[("loadforecast_energy_wh", Value::from(3))]),
            ),
        )
        .field(
            "line_dash",
            Type::dict(Type::Str, literal(&["solid", "dashed", "dotted"])),
            dict_field(
                "Line dash of solution chart columns and commands.",
                str_dict(&[("elec_price_amt_kwh", Value::from("dotted"))]),
            ),
        )
        .field(
            "device_alias",
            Type::dict(Type::Str, alias()),
            dict_field(
                "Display names of devices (device id -> name) on the plan page.",
                str_dict(&[("battery1", Value::from("House battery"))]),
            ),
        )
        .field(
            "plan_table_open",
            Type::Bool,
            Field::default(false).json_schema_extra(extra(
                "Energy management plan table open on page load. Defaults to False.",
                None,
            )),
        )
        .field(
            "energy_kwh",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Energy in kWh instead of Wh in the solution chart. Defaults to True.",
                None,
            )),
        )
        .field(
            "factor_percent",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Factors in % instead of 0.0..1.0 in the solution chart. Defaults to True.",
                None,
            )),
        )
        .field(
            "price_minor_unit",
            Type::Bool,
            Field::default(true).json_schema_extra(extra(
                "Electricity price in the minor unit of the currency per kWh (e.g. ct/kWh for \
                 EUR, Rp./kWh for CHF) instead of currency/kWh in the solution chart. Has no \
                 effect for currencies without a minor unit. Defaults to True.",
                None,
            )),
        )
        .build()
}

/// `server/rest/optimizecompatmodels.py:HourlyForecast`.
fn hourly_forecast() -> Arc<ModelClass> {
    let floats = || Type::list(Type::Float);
    let deprecated = || str_dict(&[("deprecated", Value::Bool(true))]);
    let copy = |name: &'static str| {
        move |model: &eos_pydantic::value::ModelInstance| model.get(name).cloned().expect("a field")
    };
    with_uuid(declare("HourlyForecast").config(Config {
        populate_by_name: true,
        extra: Extra::Ignore,
        ..pydantic_base_config()
    }))
    .field(
        "pv_forecast_wh",
        floats(),
        Field::required()
            .validation_alias(&["pv_forecast_wh", "pv_prognose_wh"])
            .json_schema_extra(extra(
                "An array of floats representing the forecasted photovoltaic output in watts \
                 for different time intervals.",
                None,
            )),
    )
    .field(
        "electricity_price_per_wh",
        floats(),
        Field::required()
            .validation_alias(&["electricity_price_per_wh", "strompreis_euro_pro_wh"])
            .json_schema_extra(extra(
                "An array of floats representing the electricity price per watt-hour for \
                 different time intervals.",
                None,
            )),
    )
    .field(
        "feed_in_tariff_per_wh",
        Type::Union(vec![floats(), Type::Float]),
        Field::required()
            .validation_alias(&["feed_in_tariff_per_wh", "einspeiseverguetung_euro_pro_wh"])
            .json_schema_extra(extra(
                "A float or array of floats representing the feed-in compensation per \
                 watt-hour.",
                None,
            )),
    )
    .field(
        "price_per_wh_battery",
        Type::Float,
        Field::required()
            .validation_alias(&["price_per_wh_battery", "preis_euro_pro_wh_akku"])
            .json_schema_extra(extra(
                "A float representing the cost of battery energy per watt-hour.",
                None,
            )),
    )
    .field(
        "total_load",
        floats(),
        Field::required()
            .validation_alias(&["total_load", "gesamtlast"])
            .json_schema_extra(extra(
                "An array of floats representing the total load (consumption) in watts for \
                 different time intervals.",
                None,
            )),
    )
    .computed_field(
        "pv_prognose_wh",
        floats(),
        Some("Deprecated: Use pv_forecast_wh instead."),
        copy("pv_forecast_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .computed_field(
        "strompreis_euro_pro_wh",
        floats(),
        Some("Deprecated: Use electricity_price_per_wh instead."),
        copy("electricity_price_per_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .computed_field(
        "einspeiseverguetung_euro_pro_wh",
        Type::Union(vec![floats(), Type::Float]),
        Some("Deprecated: Use feed_in_tariff_per_wh instead."),
        copy("feed_in_tariff_per_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .computed_field(
        "preis_euro_pro_wh_akku",
        Type::Float,
        Some("Deprecated: Use price_per_wh_battery instead."),
        copy("price_per_wh_battery"),
    )
    .computed_json_schema_extra(deprecated())
    .computed_field(
        "gesamtlast",
        floats(),
        Some("Deprecated: Use total_load instead."),
        copy("total_load"),
    )
    .computed_json_schema_extra(deprecated())
    .model_validator(
        "validate_list_length",
        model_after(|model| {
            let pv_forecast_length = items(attr(model, "pv_forecast_wh")).len();
            let tariff = attr(model, "feed_in_tariff_per_wh");
            if pv_forecast_length != items(attr(model, "electricity_price_per_wh")).len()
                || pv_forecast_length != items(attr(model, "total_load")).len()
                || (matches!(tariff, Value::List(_)) && pv_forecast_length != items(tariff).len())
            {
                return Err(value_error("Input lists have different lengths"));
            }
            Ok(())
        }),
    )
    .build()
}

/// `devices/profile/profilecurve.py:CurveInterpolation` and `OutOfRangeBehavior`.
fn curve_enums() -> (Arc<EnumClass>, Arc<EnumClass>) {
    let interpolation = EnumClass::new(
        "CurveInterpolation",
        EnumKind::StrMixin,
        vec![
            ("LINEAR", Value::from("linear")),
            ("NEAREST", Value::from("nearest")),
            ("NONE", Value::from("none")),
        ],
    );
    let out_of_range = EnumClass::new(
        "OutOfRangeBehavior",
        EnumKind::StrMixin,
        vec![
            ("CLAMP_TO_NEAREST", Value::from("clamp_to_nearest")),
            ("REJECT", Value::from("reject")),
        ],
    );
    (interpolation, out_of_range)
}

/// `devices/profile/batteryprofile.py:EfficiencyCurve` (a `ProfileBaseModel`).
fn efficiency_curve(
    interpolation: &Arc<EnumClass>,
    out_of_range: &Arc<EnumClass>,
) -> Arc<ModelClass> {
    with_uuid(declare("EfficiencyCurve").config(Config {
        extra: Extra::Forbid,
        ..pydantic_base_config()
    }))
    .field(
        "description",
        Type::optional(Type::Str),
        Field::default(Value::None).json_schema_extra(extra(
            "Free-form note about the source or meaning of this curve.",
            Some(vec![Value::from("Charge efficiency of a typical LFP pack")]),
        )),
    )
    .field(
        "c_rate",
        Type::list(Type::Float),
        Field::required().min_length(2).json_schema_extra(extra(
            "Strictly increasing absolute C-rate breakpoints.",
            Some(vec![floats_value(&[0.05, 0.1, 0.25, 0.5, 1.0])]),
        )),
    )
    .field(
        "efficiency",
        Type::list(Type::Float),
        Field::required().min_length(2).json_schema_extra(extra(
            "Efficiency fractions corresponding to each C-rate.",
            Some(vec![floats_value(&[0.90, 0.94, 0.96, 0.95, 0.91])]),
        )),
    )
    .field(
        "interpolation",
        Type::Enum(Arc::clone(interpolation)),
        Field::default(interpolation.member("LINEAR"))
            .json_schema_extra(extra("Interpolation between C-rate breakpoints.", None)),
    )
    .field(
        "out_of_range_behavior",
        Type::Enum(Arc::clone(out_of_range)),
        Field::default(out_of_range.member("CLAMP_TO_NEAREST")).json_schema_extra(extra(
            "Clamp to the nearest endpoint or reject out-of-range C-rates.",
            None,
        )),
    )
    .field_validator(
        &["c_rate"],
        "valid_c_rates",
        after(|value| {
            let values = floats(value);
            if values.iter().any(|value| *value < 0.0) {
                return Err(value_error("C-rate breakpoints must be non-negative"));
            }
            if values.windows(2).any(|pair| pair[1] <= pair[0]) {
                return Err(value_error(
                    "C-rate breakpoints must be strictly increasing",
                ));
            }
            Ok(value.clone())
        }),
    )
    .field_validator(
        &["efficiency"],
        "valid_efficiencies",
        after(|value| {
            if floats(value)
                .iter()
                .any(|value| !(0.0 < *value && *value <= 1.0))
            {
                return Err(value_error("efficiency values must be in the range (0, 1]"));
            }
            Ok(value.clone())
        }),
    )
    .model_validator(
        "matching_lengths",
        model_after(|model| {
            if items(attr(model, "c_rate")).len() != items(attr(model, "efficiency")).len() {
                return Err(value_error(
                    "c_rate and efficiency must contain the same number of values",
                ));
            }
            Ok(())
        }),
    )
    .build()
}

/// `devices/heatpump.py:HeatPumpCOPPoint`.
fn heat_pump_cop_point() -> Arc<ModelClass> {
    with_uuid(declare("HeatPumpCOPPoint").config(heat_pump_config()))
        .field("outdoor_temperature_c", finite_number(), Field::required())
        .field("delivery_temperature_c", finite_number(), Field::required())
        .field("cop", finite_number(), Field::required().gt(0))
        .build()
}

/// `devices/heatpump.py:HeatPumpOperatingPoint`.
fn heat_pump_operating_point() -> Arc<ModelClass> {
    with_uuid(declare("HeatPumpOperatingPoint").config(heat_pump_config()))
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
                if py_strip(text(attr(model, "point_id"))).is_empty()
                    || py_strip(text(attr(model, "source"))).is_empty()
                {
                    return Err(value_error(
                        "Operating-point ID and source must not be blank",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `devices/heatpump.py:HeatPumpProvenance`.
fn heat_pump_provenance() -> Arc<ModelClass> {
    with_uuid(declare("HeatPumpProvenance").config(heat_pump_config()))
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

/// `thermal/thermaldistribution.py:DistributionTemperatureBounds`.
fn distribution_temperature_bounds() -> Arc<ModelClass> {
    declare("DistributionTemperatureBounds")
        .config(thermal_config())
        .field("min_temperature_c", finite_number(), Field::required())
        .field("max_temperature_c", finite_number(), Field::required())
        .model_validator(
            "ordered_bounds",
            model_after(|model| {
                if float(attr(model, "min_temperature_c")) > float(attr(model, "max_temperature_c"))
                {
                    return Err(value_error(
                        "Distribution temperature minimum must not exceed maximum",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `thermal/thermaldistribution.py:AirFanLevel`.
fn air_fan_level() -> Arc<ModelClass> {
    declare("AirFanLevel")
        .config(thermal_config())
        .field("level_id", nonempty_text(), Field::required())
        .field(
            "conductance_w_per_k",
            bounded_float(Some(0), None),
            Field::required(),
        )
        .field(
            "electric_power_w",
            Type::optional(bounded_float(None, Some(0))),
            Field::default(Value::None),
        )
        .field(
            "electricity_included_in_cop",
            Type::optional(Type::Bool),
            Field::default(Value::None).strict(true),
        )
        .build()
}

/// `thermal/thermaldistribution.py:AirDistributionSettings`.
fn air_distribution_settings(
    bounds: &Arc<ModelClass>,
    fan_level: &Arc<ModelClass>,
) -> Arc<ModelClass> {
    declare("AirDistributionSettings")
        .config(thermal_config())
        .field("kind", literal(&["air"]), Field::default("air"))
        .field(
            "air_capacity_j_per_k",
            bounded_float(Some(0), None),
            Field::required(),
        )
        .field(
            "air_temperature_bounds",
            Type::Model(Arc::clone(bounds)),
            Field::required(),
        )
        .field(
            "fan_levels",
            Type::tuple_of(Type::Model(Arc::clone(fan_level))),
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
                let identifiers: Vec<&str> = items(attr(model, "fan_levels"))
                    .iter()
                    .map(|level| text(attr(level, "level_id")))
                    .collect();
                let mut distinct = identifiers.clone();
                distinct.sort_unstable();
                distinct.dedup();
                if distinct.len() != identifiers.len() {
                    return Err(value_error("Air fan level IDs must be unique"));
                }
                if !identifiers.contains(&text(attr(model, "default_fan_level_id"))) {
                    return Err(value_error(
                        "Default fan level must reference a declared level",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `thermal/thermaltracking.py:ThermalTrackingSettings`.
fn thermal_tracking_settings() -> Arc<ModelClass> {
    let seconds = |default: i64| Field::default(default).strict(true).gt(0);
    declare("ThermalTrackingSettings")
        .config(thermal_config())
        .field("enabled", Type::StrictBool, Field::default(false))
        .field(
            "operation",
            literal(&["pilot", "continuous"]),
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
        .field("lease_seconds", Type::Int, seconds(150).le(300))
        .field("operator_max_age_seconds", Type::Int, seconds(90))
        .field("room_max_age_seconds", Type::Int, seconds(180))
        .field("presence_max_age_seconds", Type::Int, seconds(90))
        .field("source_max_age_seconds", Type::Int, seconds(1800))
        .field("absence_delay_seconds", Type::Int, seconds(1800))
        .model_validator(
            "require_enabled_zone",
            model_after(|model| {
                if matches!(attr(model, "enabled"), Value::Bool(true))
                    && matches!(attr(model, "zone_id"), Value::None)
                {
                    return Err(value_error(
                        "An enabled tracking pilot requires an explicit zone_id",
                    ));
                }
                Ok(())
            }),
        )
        .build()
}

/// `thermal/thermalsettings.py:ThermalDistributionMeasurementBindings`.
fn thermal_distribution_measurement_bindings() -> Arc<ModelClass> {
    let key = || Field::default(Value::None);
    with_uuid(
        declare("ThermalDistributionMeasurementBindings").config(Config {
            extra: Extra::Forbid,
            ..pydantic_base_config()
        }),
    )
    .field(
        "air_temperature_measurement_key",
        Type::optional(Type::Str),
        key(),
    )
    .field(
        "water_temperature_measurement_key",
        Type::optional(Type::Str),
        key(),
    )
    .field(
        "emitter_temperature_measurement_key",
        Type::optional(Type::Str),
        key(),
    )
    .field(
        "buffer_temperature_measurement_key",
        Type::optional(Type::Str),
        key(),
    )
    .field_validator(
        &["*"],
        "require_nonblank_keys",
        after(|value| {
            if let Some(key) = value.as_str_like()
                && py_strip(key).is_empty()
            {
                return Err(value_error(
                    "Distribution temperature measurement keys must not be blank",
                ));
            }
            Ok(value.clone())
        }),
    )
    .build()
}

/// `thermal/thermalsettings.py:ThermalDistributionObserverSettings`.
fn thermal_distribution_observer_settings() -> Arc<ModelClass> {
    with_uuid(
        declare("ThermalDistributionObserverSettings").config(Config {
            extra: Extra::Forbid,
            ..pydantic_base_config()
        }),
    )
    .field(
        "maximum_emitter_uncertainty_c",
        finite_number(),
        Field::required().gt(0),
    )
    .field(
        "maximum_steps",
        Type::Int,
        Field::default(20000).gt(0).le(200_000).strict(true),
    )
    .build()
}

// --------------------------------------------------------------------------------------
// The registry
// --------------------------------------------------------------------------------------

/// The module, qualified name and docstring of each class, in the order of the target's
/// `describe_classes`.
const CLASS_INFOS: &[(&str, &str, Option<&str>)] = &[
    (
        "EOSdashPlanSettings",
        "akkudoktoreos.server.dash.dashsettings",
        Some(
            "EOSdash plan page settings.\n\nKeys are the columns of the optimization solution chart (e.g. ``battery1_soc_factor``)\nor EMS plan commands (operation modes) with the prefix ``mode_``\n(e.g. ``mode_SELF_CONSUMPTION``). A command applies to the plan timeline and to the\noperation mode factor columns of all devices. Only choices of the user are stored,\neverything else uses the defaults of EOSdash.\n",
        ),
    ),
    (
        "HourlyForecast",
        "akkudoktoreos.server.rest.optimizecompatmodels",
        Some("Encapsulates energy-related forecasts and costs used in hourly optimization."),
    ),
    (
        "EfficiencyCurve",
        "akkudoktoreos.devices.profile.batteryprofile",
        Some(
            "Battery charge or discharge efficiency as a function of C-rate.\n\nUnless the profile sets an efficiency reference capacity, C-rate uses the capacity\nconfigured on the device if set, else the nominal capacity of the profile.\nEfficiency is expressed as a fraction in the range (0, 1].\n",
        ),
    ),
    (
        "CurveInterpolation",
        "akkudoktoreos.devices.profile.profilecurve",
        Some(
            "Interpolation strategy of a one-dimensional curve.\n\nAttributes:\n    LINEAR: Interpolate linearly between neighbouring breakpoints.\n    NEAREST: Take the value of the nearest breakpoint; a query exactly\n        between two breakpoints takes the lower one.\n    NONE: Only exact breakpoints yield a value; anything else yields None.\n",
        ),
    ),
    (
        "OutOfRangeBehavior",
        "akkudoktoreos.devices.profile.profilecurve",
        Some(
            "Behavior when a query lies outside the axis range but inside cutoffs.\n\nAttributes:\n    CLAMP_TO_NEAREST: Return the value at the nearest edge.\n    REJECT: Return None for the out-of-range query.\n",
        ),
    ),
    (
        "HeatPumpCOPPoint",
        "akkudoktoreos.devices.heatpump",
        Some("A COP sample at explicit outdoor and delivery rating temperatures."),
    ),
    (
        "HeatPumpOperatingPoint",
        "akkudoktoreos.devices.heatpump",
        Some(
            "A paired heat/electric rating, distinct from independent min/max ranges.\n\nInterpolation across heat load is meaningful only at matching weather and\ndelivery conditions. Source-labelled nominal, part-load and maximum tests\nmust not be mistaken for a fixed-COP map at every compressor load.\n",
        ),
    ),
    (
        "HeatPumpProvenance",
        "akkudoktoreos.devices.heatpump",
        Some("Declared evidence and rating limitations, not an automatic verification."),
    ),
    (
        "DistributionTemperatureBounds",
        "akkudoktoreos.thermal.thermaldistribution",
        Some("Explicit finite domain of an additional modeled temperature node."),
    ),
    (
        "AirFanLevel",
        "akkudoktoreos.thermal.thermaldistribution",
        Some(
            "Declared mixing conductance and optional continuous fan electricity.\n\nConductance is calibrated or measured effective heat exchange. It is not\nautomatically inferred from an appliance's nominal airflow or a fan command.\n",
        ),
    ),
    (
        "AirDistributionSettings",
        "akkudoktoreos.thermal.thermaldistribution",
        Some(
            "A near-unit air node exchanging heat with the occupied room.\n\nCapacity may include explicitly identified local solids. It is not a CFD\nvolume, an appliance inlet measurement or a universal manufacturer value.\nThe selected fan/mixing profile is exogenous, not optimized here. A native\nunit's fan behavior while its thermostat is OFF is not inferred.\n",
        ),
    ),
    (
        "ThermalTrackingSettings",
        "akkudoktoreos.thermal.thermaltracking",
        Some("Disabled-by-default limits for a separate room-target pilot."),
    ),
    (
        "ThermalDistributionMeasurementBindings",
        "akkudoktoreos.thermal.thermalsettings",
        Some(
            "Explicit temperature channels for physical distribution-state meanings.\n\nA water-loop state is not automatically a supply or return thermometer.\nBind a sensor only when its meaning matches the calibrated model node.\n",
        ),
    ),
    (
        "ThermalDistributionObserverSettings",
        "akkudoktoreos.thermal.thermalsettings",
        Some(
            "Opt-in solid/slab observer with an explicitly accepted initial-state width.\n\nThis limit bounds only propagated initial-state uncertainty under the\nconfigured physical parameters, not measurement noise or model error.\nThe zone's minimum state-history duration also applies to this observer.\n",
        ),
    ),
];

/// The models by their Python name, in the order of the target's `MODELS`, and the
/// registry with the facts of each class.
struct Classes {
    registry: Registry,
    models: Vec<Arc<ModelClass>>,
}

impl Classes {
    fn model(&self, name: &str) -> &Arc<ModelClass> {
        self.models
            .iter()
            .find(|class| class.name == name)
            .unwrap_or_else(|| panic!("no model {name}"))
    }
}

/// `class <name>(...):` in its module, with its docstring.
fn declare(name: &str) -> ModelBuilder {
    let facts = info(name);
    let builder = ModelBuilder::new(name).module(&facts.module);
    match &facts.doc {
        Some(doc) => builder.doc(doc),
        None => builder,
    }
}

fn info(name: &str) -> ClassInfo {
    let (_, module, doc) = CLASS_INFOS
        .iter()
        .find(|(key, _, _)| *key == name)
        .unwrap_or_else(|| panic!("no facts of {name}"));
    ClassInfo::new(module, name, *doc)
}

fn classes() -> &'static Classes {
    static CLASSES: OnceLock<Classes> = OnceLock::new();
    CLASSES.get_or_init(|| {
        let (interpolation, out_of_range) = curve_enums();
        let bounds = distribution_temperature_bounds();
        let fan_level = air_fan_level();
        let models = vec![
            eosdash_plan_settings(),
            hourly_forecast(),
            efficiency_curve(&interpolation, &out_of_range),
            heat_pump_cop_point(),
            heat_pump_operating_point(),
            heat_pump_provenance(),
            air_distribution_settings(&bounds, &fan_level),
            bounds,
            fan_level,
            thermal_tracking_settings(),
            thermal_distribution_measurement_bindings(),
            thermal_distribution_observer_settings(),
        ];
        let mut registry = Registry::new();
        for class in &models {
            registry.model(class);
        }
        for class in [&interpolation, &out_of_range] {
            registry.enum_class(class, info(&class.name));
        }
        Classes { registry, models }
    })
}

fn mode_of(text: &str) -> Mode {
    match text {
        "validation" => Mode::Validation,
        "serialization" => Mode::Serialization,
        other => panic!("no mode {other}"),
    }
}

fn pairs(value: &Golden) -> Result<Vec<(String, Mode)>, Error> {
    value
        .as_list()?
        .iter()
        .map(|pair| {
            let pair = pair.as_list()?;
            Ok((pair[0].as_str()?.to_owned(), mode_of(pair[1].as_str()?)))
        })
        .collect()
}

// --------------------------------------------------------------------------------------
// The cases
// --------------------------------------------------------------------------------------

#[test]
fn model_json_schema_of_eos_models() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/models/model_json_schema")?.calls {
        let by_alias = call.arg("by_alias")?;
        let options = Options {
            by_alias: if by_alias.is_null() {
                None
            } else {
                Some(by_alias.as_bool()?)
            },
            ..Options::mode(mode_of(call.arg("mode")?.as_str()?))
        };
        let class = classes.model(call.arg("model")?.as_str()?);
        let result = model_json_schema(&classes.registry, class, &options)
            .map(|g| (Json::Object(g.schema), g.warnings));
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn models_json_schema_of_eos_models() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/models/models_json_schema")?.calls {
        let models: Vec<(Arc<ModelClass>, Mode)> = pairs(call.arg("models")?)?
            .into_iter()
            .map(|(name, mode)| (Arc::clone(classes.model(&name)), mode))
            .collect();
        let result = models_json_schema(
            &classes.registry,
            &models,
            None,
            None,
            None,
            eos_pydantic_schema::DEFAULT_REF_TEMPLATE,
        )
        .map(|many| {
            let json = Json::Object(Object::of([
                (
                    "schemas",
                    Json::Array(many.schemas.into_iter().map(Json::Object).collect()),
                ),
                ("definitions", Json::Object(many.definitions)),
            ]));
            (json, many.warnings)
        });
        report.add(call.compare_result(outcome(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn get_definitions_of_eos_models() -> Result<(), Error> {
    let classes = classes();
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/models/get_definitions")?.calls {
        let fields: Vec<ApiField> = pairs(call.arg("models")?)?
            .into_iter()
            .map(|(name, mode)| {
                ApiField::new(&name, Type::Model(Arc::clone(classes.model(&name))), mode)
            })
            .collect();
        let separate = call.arg("separate_input_output_schemas")?.as_bool()?;
        report.add(call.compare_result(definitions_outcome(&classes.registry, &fields, separate)));
    }
    report.finish();
    Ok(())
}

#[test]
fn describe_classes_states_the_python_facts() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pydanticschema/models/describe_classes")?.calls {
        // A model states its facts itself, an enum through the registry's `ClassInfo`.
        let classes = classes();
        let described = Golden::map(CLASS_INFOS.iter().map(|(name, _, _)| {
            let facts = match classes.models.iter().find(|class| class.name == *name) {
                Some(class) => ClassInfo::new(
                    class.module.as_deref().unwrap_or("__main__"),
                    class.qualified_name(),
                    class.doc.as_deref(),
                ),
                None => info(name),
            };
            (
                *name,
                Golden::map([
                    ("module", Golden::Str(facts.module)),
                    ("qualname", Golden::Str(facts.qualname)),
                    ("doc", facts.doc.map_or(Golden::Null, Golden::Str)),
                ]),
            )
        }));
        report.add(call.compare_result(described));
    }
    report.finish();
    Ok(())
}
