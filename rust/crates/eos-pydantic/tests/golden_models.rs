//! Replays the golden cases of `parity/targets/pydanticmodels.py`: date-free models of EOS,
//! declared here line by line as their Python classes declare them, and a comparison of the
//! declarations with the field descriptions pydantic records for each class.

mod common;

use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::{Arc, OnceLock};

use common::{Registry, encode};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::schema::{
    Config, Default, Extra, Field, FieldValidatorFn, Meta, ModelBuilder, ModelClass,
    ModelValidatorFn, Type,
};
use eos_pydantic::validate::FnError;
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Value};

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
/// fresh UUID per instance, as `uuid4` gives (no case records its value, so they count up).
fn with_uuid(builder: ModelBuilder) -> ModelBuilder {
    static NEXT: AtomicU64 = AtomicU64::new(1);
    builder.private_attr("_uuid", || {
        let n = NEXT.fetch_add(1, Ordering::Relaxed);
        Value::from(format!("00000000-0000-4000-8000-{n:012x}"))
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

/// `Positive` (`ge=None, gt=0`) and `Nonnegative` (`ge=0`) of `thermaldistribution.py`: the
/// bounds are the int `0`, as in Python (the float schema compares with `0.0`).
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
    with_uuid(ModelBuilder::new("EOSdashPlanSettings").config(pydantic_base_config()))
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
        move |model: &eos_pydantic::value::ModelInstance| model.getattr(name).cloned()
    };
    with_uuid(ModelBuilder::new("HourlyForecast").config(Config {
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
    .try_computed_field(
        "pv_prognose_wh",
        floats(),
        Some("Deprecated: Use pv_forecast_wh instead."),
        copy("pv_forecast_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .try_computed_field(
        "strompreis_euro_pro_wh",
        floats(),
        Some("Deprecated: Use electricity_price_per_wh instead."),
        copy("electricity_price_per_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .try_computed_field(
        "einspeiseverguetung_euro_pro_wh",
        Type::Union(vec![floats(), Type::Float]),
        Some("Deprecated: Use feed_in_tariff_per_wh instead."),
        copy("feed_in_tariff_per_wh"),
    )
    .computed_json_schema_extra(deprecated())
    .try_computed_field(
        "preis_euro_pro_wh_akku",
        Type::Float,
        Some("Deprecated: Use price_per_wh_battery instead."),
        copy("price_per_wh_battery"),
    )
    .computed_json_schema_extra(deprecated())
    .try_computed_field(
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
    with_uuid(ModelBuilder::new("EfficiencyCurve").config(Config {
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
    with_uuid(ModelBuilder::new("HeatPumpCOPPoint").config(heat_pump_config()))
        .field("outdoor_temperature_c", finite_number(), Field::required())
        .field("delivery_temperature_c", finite_number(), Field::required())
        .field("cop", finite_number(), Field::required().gt(0))
        .build()
}

/// `devices/heatpump.py:HeatPumpOperatingPoint`.
fn heat_pump_operating_point() -> Arc<ModelClass> {
    with_uuid(ModelBuilder::new("HeatPumpOperatingPoint").config(heat_pump_config()))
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
    with_uuid(ModelBuilder::new("HeatPumpProvenance").config(heat_pump_config()))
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
    ModelBuilder::new("DistributionTemperatureBounds")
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
    ModelBuilder::new("AirFanLevel")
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
    ModelBuilder::new("AirDistributionSettings")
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
    ModelBuilder::new("ThermalTrackingSettings")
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
        ModelBuilder::new("ThermalDistributionMeasurementBindings").config(Config {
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
        ModelBuilder::new("ThermalDistributionObserverSettings").config(Config {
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
        Field::default(20000).strict(true).gt(0).le(200_000),
    )
    .build()
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry {
            omit_private: true,
            ..Registry::default()
        };
        let (interpolation, out_of_range) = curve_enums();
        let bounds = distribution_temperature_bounds();
        let fan_level = air_fan_level();
        registry.add(&[
            &eosdash_plan_settings(),
            &hourly_forecast(),
            &efficiency_curve(&interpolation, &out_of_range),
            &heat_pump_cop_point(),
            &heat_pump_operating_point(),
            &heat_pump_provenance(),
            &air_distribution_settings(&bounds, &fan_level),
            &bounds,
            &fan_level,
            &thermal_tracking_settings(),
            &thermal_distribution_measurement_bindings(),
            &thermal_distribution_observer_settings(),
        ]);
        for class in [interpolation, out_of_range] {
            registry.enums.insert(class.name.clone(), class);
        }
        registry
    })
}

// --------------------------------------------------------------------------------------
// The field descriptions
// --------------------------------------------------------------------------------------

fn optional_str(text: Option<&String>) -> Golden {
    text.map_or(Golden::Null, |text| Golden::Str(text.clone()))
}

fn optional_value(value: Option<&Value>) -> Golden {
    value.map_or(Golden::Null, encode)
}

/// What `describe` of the target records, from a declaration.
fn description(class: &ModelClass) -> Golden {
    let fields = class
        .fields
        .iter()
        .map(|field| {
            let info = &field.field;
            let (required, default, factory, factory_name) = match &info.default {
                Default::Required => (true, Golden::Null, Golden::Null, Golden::Null),
                Default::Value(value) => (false, encode(value), Golden::Null, Golden::Null),
                Default::Factory(func, name) => (
                    false,
                    Golden::Null,
                    encode(&func().expect("the factories of EOS do not raise here")),
                    Golden::Str(name.clone()),
                ),
            };
            Golden::map([
                ("name", Golden::Str(field.name.clone())),
                ("required", Golden::Bool(required)),
                ("default", default),
                ("factory", factory),
                ("factory_name", factory_name),
                ("alias", optional_str(info.alias.as_ref())),
                (
                    "validation_alias",
                    Golden::List(
                        info.validation_alias
                            .iter()
                            .cloned()
                            .map(Golden::Str)
                            .collect(),
                    ),
                ),
                (
                    "serialization_alias",
                    optional_str(info.serialization_alias.as_ref()),
                ),
                ("title", optional_str(info.title.as_ref())),
                ("description", optional_str(info.description.as_ref())),
                ("examples", optional_value(info.examples.as_ref())),
                ("deprecated", optional_str(info.deprecated.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(info.json_schema_extra.as_ref()),
                ),
                ("exclude", Golden::Bool(info.exclude)),
                ("frozen", Golden::Bool(info.frozen)),
                ("repr", Golden::Bool(info.repr)),
                (
                    "annotation",
                    Golden::Str(annotation_text(bare_annotation(&field.annotation))),
                ),
                (
                    "metadata",
                    Golden::List(
                        field_metadata(&field.annotation, info)
                            .into_iter()
                            .map(Golden::Str)
                            .collect(),
                    ),
                ),
                ("discriminator", optional_str(info.discriminator.as_ref())),
                (
                    "validate_default",
                    info.validate_default.map_or(Golden::Null, Golden::Bool),
                ),
            ])
        })
        .collect();
    let computed = class
        .computed
        .iter()
        .map(|computed| {
            Golden::map([
                ("name", Golden::Str(computed.name.clone())),
                (
                    "return_type",
                    Golden::Str(annotation_text(&computed.return_type)),
                ),
                ("description", optional_str(computed.description.as_ref())),
                (
                    "json_schema_extra",
                    optional_value(computed.json_schema_extra.as_ref()),
                ),
                ("repr", Golden::Bool(computed.repr)),
            ])
        })
        .collect();
    let defaults = Config::default();
    let config = &class.config;
    let mut entries: Vec<(&str, Golden)> = Vec::new();
    if config.extra != defaults.extra {
        let extra = match config.extra {
            Extra::Forbid => "forbid",
            Extra::Allow => "allow",
            Extra::Ignore => "ignore",
        };
        entries.push(("extra", Golden::Str(extra.into())));
    }
    for (key, value, default) in [
        ("frozen", config.frozen, defaults.frozen),
        (
            "validate_assignment",
            config.validate_assignment,
            defaults.validate_assignment,
        ),
        (
            "populate_by_name",
            config.populate_by_name,
            defaults.populate_by_name,
        ),
        (
            "use_enum_values",
            config.use_enum_values,
            defaults.use_enum_values,
        ),
        (
            "arbitrary_types_allowed",
            config.arbitrary_types_allowed,
            defaults.arbitrary_types_allowed,
        ),
        (
            "allow_inf_nan",
            config.allow_inf_nan,
            defaults.allow_inf_nan,
        ),
        ("strict", config.strict, defaults.strict),
        (
            "validate_default",
            config.validate_default,
            defaults.validate_default,
        ),
    ] {
        if value != default {
            entries.push((key, Golden::Bool(value)));
        }
    }
    let names = |fields: &[String]| Golden::List(fields.iter().cloned().map(Golden::Str).collect());
    let field_validators = class
        .field_validators
        .iter()
        .map(|validator| {
            let mode = match validator.func {
                FieldValidatorFn::Before(_) => "before",
                FieldValidatorFn::After(_) => "after",
                FieldValidatorFn::Wrap(_) => "wrap",
                FieldValidatorFn::Plain(_) => "plain",
            };
            Golden::map([
                ("name", Golden::Str(validator.name.clone())),
                ("fields", names(&validator.fields)),
                ("mode", Golden::Str(mode.into())),
            ])
        })
        .collect();
    let model_validators = class
        .model_validators
        .iter()
        .map(|validator| {
            let mode = match validator.func {
                ModelValidatorFn::Before(_) => "before",
                ModelValidatorFn::After(_) | ModelValidatorFn::AfterInPlace(_) => "after",
                ModelValidatorFn::Wrap(_) => "wrap",
            };
            Golden::map([
                ("name", Golden::Str(validator.name.clone())),
                ("mode", Golden::Str(mode.into())),
            ])
        })
        .collect();
    let field_serializers = class
        .field_serializers
        .iter()
        .map(|serializer| {
            Golden::map([
                ("name", Golden::Str(serializer.name.clone())),
                ("fields", names(&serializer.fields)),
                ("mode", Golden::Str("plain".into())),
            ])
        })
        .collect();
    Golden::map([
        ("fields", Golden::List(fields)),
        ("computed", Golden::List(computed)),
        ("config", Golden::map(entries)),
        ("field_validators", Golden::List(field_validators)),
        ("model_validators", Golden::List(model_validators)),
        ("field_serializers", Golden::List(field_serializers)),
    ])
}

/// `Type::text`, with a union of one type and `None` as `Optional[...]` (as the recorder
/// writes Python's annotations).
fn annotation_text(annotation: &Type) -> String {
    let texts = |types: &[Type]| {
        types
            .iter()
            .map(annotation_text)
            .collect::<Vec<_>>()
            .join(", ")
    };
    match annotation {
        Type::Optional(inner) => format!("Optional[{}]", annotation_text(inner)),
        Type::Union(members)
            if members.len() == 2 && members.iter().any(|m| matches!(m, Type::None)) =>
        {
            let inner = members
                .iter()
                .find(|m| !matches!(m, Type::None))
                .unwrap_or(&Type::None);
            format!("Optional[{}]", annotation_text(inner))
        }
        Type::Union(members) => format!("Union[{}]", texts(members)),
        Type::List(inner) => format!("list[{}]", annotation_text(inner)),
        Type::Set(inner) => format!("set[{}]", annotation_text(inner)),
        Type::Tuple(items) => format!("tuple[{}]", texts(items)),
        Type::TupleOf(inner) => format!("tuple[{}, ...]", annotation_text(inner)),
        Type::Dict(key, value) => {
            format!("dict[{}, {}]", annotation_text(key), annotation_text(value))
        }
        Type::Annotated(inner, metadata) => format!(
            "Annotated[{}, {}]",
            annotation_text(inner),
            metadata
                .iter()
                .map(Meta::text)
                .collect::<Vec<_>>()
                .join(", ")
        ),
        other => other.text(),
    }
}

/// `FieldInfo.annotation` without its outer `Annotated`, whose metadata pydantic moves
/// into `FieldInfo.metadata`.
fn bare_annotation(annotation: &Type) -> &Type {
    match annotation {
        Type::Annotated(inner, _) => bare_annotation(inner),
        Type::StrictBool => &Type::Bool,
        other => other,
    }
}

/// `FieldInfo.metadata`: the metadata of `Field(...)`, then the outer `Annotated`'s, as the
/// texts of the recorder.
fn field_metadata(annotation: &Type, info: &Field) -> Vec<String> {
    let mut outer = Vec::new();
    let mut current = annotation;
    while let Type::Annotated(inner, metadata) = current {
        outer.splice(0..0, metadata.iter().cloned());
        current = inner;
    }
    // `StrictBool` is `Annotated[bool, Strict()]`.
    if matches!(current, Type::StrictBool) {
        outer.insert(0, Meta::Strict(true));
    }
    info.all_metadata()
        .iter()
        .chain(outer.iter())
        .flat_map(|meta| {
            // `Meta::General` holds `_PydanticGeneralMetadata` and `AllowInfNan` together.
            let text = meta.text();
            match text.split_once(", AllowInfNan(") {
                Some((general, allow)) => vec![general.to_owned(), format!("AllowInfNan({allow}")],
                None => vec![text],
            }
        })
        .collect()
}

// --------------------------------------------------------------------------------------
// The replays
// --------------------------------------------------------------------------------------

#[test]
fn validation_errors_of_eos_models() -> Result<(), Error> {
    common::replay_validate("pydantic/models/validate", registry())
}

#[test]
fn assignment_to_eos_models() -> Result<(), Error> {
    common::replay_assign("pydantic/models/assign", registry())
}

#[test]
fn dumps_of_eos_models() -> Result<(), Error> {
    common::replay_dump("pydantic/models/dump", registry())
}

#[test]
fn equality_of_eos_models() -> Result<(), Error> {
    common::replay_equal_copy("pydantic/models/equal", registry())
}

#[test]
fn construct_of_eos_models() -> Result<(), Error> {
    common::replay_construct("pydantic/models/construct", registry())
}

#[test]
fn declarations_match_the_field_descriptions() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("pydantic/models/describe")?.calls {
        let class = registry().model(call.arg("model")?.as_str()?);
        report.add(call.compare_result(description(class)));
    }
    report.finish();
    Ok(())
}
