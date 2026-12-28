//! Battery profile documents (`batteryprofile.py`).
//!
//! The models are declared on `eos-pydantic` as the Python classes declare them. A
//! validated `BatteryProfileSettings` is read into a [`BatteryDocument`] for the
//! algorithms of [`crate::batteryprofileruntime`]. The delegates of the class that load,
//! save or compile through the store are in [`crate::profilestore`].

use std::sync::{Arc, OnceLock};

use eos_pydantic::schema::{Field, ModelClass, Type};
use eos_pydantic::value::{Int, Value};

use crate::Error;
use crate::batteryprofileruntime::{
    BatteryProfile, Interpolation, PrecomputedChargeDischargeLimitMap, compile_battery_profile,
    precompute_limit_maps, reference_efficiency_lookup, reference_max_charge_crate,
    reference_max_discharge_crate,
};
use crate::declare::{
    BATTERYPROFILE_MODULE, after, bool_field, extra, field, float_field, float_of, floats,
    floats_field, floats_value, ints_value, items, literal, model_after, optional_float_field,
    optional_str_field, profile_model, required, str_field, value_error,
};
use crate::profilecurve::{CurveInterpolation, OutOfRangeBehavior};
use crate::profilestore::parametrized_profile_document;

// --------------------------------------------------------------------------------------
// The models
// --------------------------------------------------------------------------------------

/// `Units`: units of the axes and of the limit values.
pub fn units() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(BATTERYPROFILE_MODULE, "Units")
            .field(
                "temperature",
                literal(&["degC"]),
                Field::default(Value::from("degC")).json_schema_extra(extra(
                    "Unit of the temperature axis and the hard cutoffs: 'degC'.",
                    Some(vec![Value::from("degC")]),
                )),
            )
            .field(
                "soc",
                literal(&["percent"]),
                Field::default(Value::from("percent")).json_schema_extra(extra(
                    "Unit of the SOC axis: 'percent' (0..100).",
                    Some(vec![Value::from("percent")]),
                )),
            )
            .field(
                "limit",
                literal(&["C-rate", "W", "A"]),
                Field::required().json_schema_extra(extra(
                    "Unit of the limit values. 'C-rate' (multiply by nominal capacity for power), \
                     'W' (absolute power) or 'A' (absolute current, needs nominal_voltage_v).",
                    Some(vec![Value::from("C-rate")]),
                )),
            )
            .build()
    })
}

/// `EfficiencyCurve`: battery efficiency over the C-rate.
pub fn efficiency_curve() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(BATTERYPROFILE_MODULE, "EfficiencyCurve")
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
                Type::Enum(Arc::clone(CurveInterpolation::class())),
                Field::default(CurveInterpolation::Linear.member())
                    .json_schema_extra(extra("Interpolation between C-rate breakpoints.", None)),
            )
            .field(
                "out_of_range_behavior",
                Type::Enum(Arc::clone(OutOfRangeBehavior::class())),
                Field::default(OutOfRangeBehavior::ClampToNearest.member()).json_schema_extra(
                    extra(
                        "Clamp to the nearest endpoint or reject out-of-range C-rates.",
                        None,
                    ),
                ),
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
                    Ok(())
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
                    Ok(())
                }),
            )
            .model_validator(
                "matching_lengths",
                model_after(|model| {
                    let c_rate = field(model, "c_rate").map_or(0, |value| items(value).len());
                    let efficiency =
                        field(model, "efficiency").map_or(0, |value| items(value).len());
                    if c_rate != efficiency {
                        return Err(value_error(
                            "c_rate and efficiency must contain the same number of values",
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `Axes`: the temperature and SOC breakpoints of the limit maps.
pub fn axes() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(BATTERYPROFILE_MODULE, "Axes")
            .field(
                "temperature_degC",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Strictly increasing temperature breakpoints in degrees Celsius. \
                     Rows of the limit maps align with these values.",
                    Some(vec![ints_value(&[-10, -5, 0, 5, 10, 15, 25, 35, 45, 50])]),
                )),
            )
            .field(
                "soc_percent",
                Type::list(Type::Float),
                Field::required().min_length(2).json_schema_extra(extra(
                    "Strictly increasing SOC breakpoints in percent (0..100). \
                     Columns of the limit maps align with these values.",
                    Some(vec![ints_value(&[0, 5, 10, 20, 40, 60, 80, 90, 95, 100])]),
                )),
            )
            .field_validator(
                &["temperature_degC", "soc_percent"],
                "strictly_increasing",
                after(|value| {
                    if floats(value).windows(2).any(|pair| pair[1] <= pair[0]) {
                        return Err(value_error("axis values must be strictly increasing"));
                    }
                    Ok(())
                }),
            )
            .field_validator(
                &["soc_percent"],
                "soc_in_range",
                after(|value| {
                    let values = floats(value);
                    let first = values.first().copied().unwrap_or(0.0);
                    let last = values.last().copied().unwrap_or(0.0);
                    if first < 0.0 || last > 100.0 {
                        return Err(value_error("soc_percent must lie within [0, 100]"));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `ChargeDischargeLimitMap`: a grid of non-negative limits.
pub fn charge_discharge_limit_map() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        profile_model(BATTERYPROFILE_MODULE, "ChargeDischargeLimitMap")
            .field(
                "description",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "Free-form note about what this map represents.",
                    Some(vec![Value::from(
                        "Max charge C-rate; rows = temperature, cols = SOC",
                    )]),
                )),
            )
            .field(
                "values",
                Type::list(Type::list(Type::Float)),
                Field::required().min_length(2).json_schema_extra(extra(
                    "2D grid of non-negative limit values. Rows align with \
                     axes.temperature_degC, columns with axes.soc_percent.",
                    Some(vec![Value::List(vec![
                        floats_value(&[0.0; 10]),
                        floats_value(&[0.10, 0.10, 0.15, 0.20, 0.25, 0.25, 0.15, 0.08, 0.03, 0.0]),
                        floats_value(&[0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.50, 0.25, 0.10, 0.0]),
                    ])]),
                )),
            )
            .field_validator(
                &["values"],
                "non_negative",
                after(|value| {
                    for row in items(value) {
                        if floats(row).iter().any(|x| *x < 0.0) {
                            return Err(value_error("limit values must be non-negative"));
                        }
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// `HardCutoffs`: temperatures that override the limit maps.
pub fn hard_cutoffs() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let bound = |description: &str, example: f64| {
            Field::required()
                .json_schema_extra(extra(description, Some(vec![Value::from(example)])))
        };
        profile_model(BATTERYPROFILE_MODULE, "HardCutoffs")
            .field(
                "description",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "Free-form note about the cutoffs, e.g. their source.",
                    Some(vec![Value::from("Cell manufacturer data sheet")]),
                )),
            )
            .field(
                "charge_allowed_below_degC",
                Type::Float,
                bound(
                    "Charging is inhibited strictly below this temperature.",
                    -10.0,
                ),
            )
            .field(
                "charge_allowed_above_degC",
                Type::Float,
                bound(
                    "Charging is inhibited strictly above this temperature.",
                    55.0,
                ),
            )
            .field(
                "discharge_allowed_below_degC",
                Type::Float,
                bound(
                    "Discharging is inhibited strictly below this temperature.",
                    -15.0,
                ),
            )
            .field(
                "discharge_allowed_above_degC",
                Type::Float,
                bound(
                    "Discharging is inhibited strictly above this temperature.",
                    60.0,
                ),
            )
            .model_validator(
                "ordered",
                model_after(|model| {
                    let get = |name: &str| field(model, name).and_then(float_of).unwrap_or(0.0);
                    if get("charge_allowed_below_degC") >= get("charge_allowed_above_degC") {
                        return Err(value_error(
                            "charge cutoff lower bound must be < upper bound",
                        ));
                    }
                    if get("discharge_allowed_below_degC") >= get("discharge_allowed_above_degC") {
                        return Err(value_error(
                            "discharge cutoff lower bound must be < upper bound",
                        ));
                    }
                    Ok(())
                }),
            )
            .build()
    })
}

/// An optional float field with `gt=0` and, if `finite`, `allow_inf_nan=False`.
fn positive_optional(finite: bool, description: &str, examples: Vec<Value>) -> Field {
    let field = Field::default(Value::None).gt(0);
    let field = if finite {
        field.allow_inf_nan(false)
    } else {
        field
    };
    field.json_schema_extra(extra(description, Some(examples)))
}

/// `ProfileDocument[BatteryProfile]`, the base of [`battery_profile_settings`].
pub fn profile_document_of_battery_profile() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| parametrized_profile_document("BatteryProfile", BATTERYPROFILE_MODULE))
}

/// `BatteryProfileSettings(ProfileBaseModel, ProfileDocument[BatteryProfile])`: the battery
/// profile document (kind `battery`).
#[allow(clippy::too_many_lines)]
pub fn battery_profile_settings() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        let soc_bound = |description: &str, example: f64| {
            Field::required()
                .ge(0)
                .le(100)
                .json_schema_extra(extra(description, Some(vec![Value::from(example)])))
        };
        let described =
            |description: &str| Field::required().json_schema_extra(extra(description, None));
        profile_model(BATTERYPROFILE_MODULE, "BatteryProfileSettings")
            .subclass_of(profile_document_of_battery_profile())
            .field(
                "schema_version",
                Type::Str,
                Field::default(Value::from("1.1")).json_schema_extra(extra(
                    "Version of this schema, for forward-compatibility.",
                    Some(vec![Value::from("1.1")]),
                )),
            )
            .field(
                "battery_model",
                Type::Str,
                Field::required().min_length(1).json_schema_extra(extra(
                    "Model name of the battery pack.",
                    Some(vec![Value::from("BYD Battery-Box Premium HVS")]),
                )),
            )
            .field(
                "chemistry",
                Type::optional(Type::Str),
                Field::default(Value::None).json_schema_extra(extra(
                    "Cell chemistry, if relevant for interpretation.",
                    Some(vec![Value::from("LFP")]),
                )),
            )
            .field(
                "nominal_voltage_v",
                Type::optional(Type::Float),
                positive_optional(
                    false,
                    "Nominal voltage, used to convert power to current.",
                    vec![Value::from(102.4)],
                ),
            )
            .field(
                "scale_efficiency_curves",
                Type::Bool,
                Field::default(Value::Bool(false)).json_schema_extra(extra(
                    "Use a single efficiency adjustment as the value at the configured maximum \
                     power for its direction. Scale the profile's loss fractions at other \
                     loads. False keeps single values constant.",
                    Some(vec![Value::Bool(true), Value::Bool(false)]),
                )),
            )
            .field(
                "efficiency_reference_capacity_wh",
                Type::optional(Type::Int),
                Field::default(Value::None).gt(0).json_schema_extra(extra(
                    "Fixed reference capacity [Wh] for efficiency curves only. Multiply \
                     C-rate by this value for the power in W, independent of installed pack \
                     size. Useful for AC vehicle chargers. If omitted, use the installed \
                     capacity.",
                    Some(vec![Value::None, Value::from(50000)]),
                )),
            )
            .field(
                "nominal_capacity_wh",
                Type::optional(Type::Float),
                positive_optional(
                    true,
                    "Nominal capacity of this battery model [Wh]. Required for the profile \
                     of a specific battery model. A generic profile, whose limits are \
                     C-rates, leaves it out; the battery device then has to set \
                     'profile_adjustment.nominal_capacity_wh'.",
                    vec![Value::None, Value::from(10240.0)],
                ),
            )
            .field(
                "max_charge_power_w",
                Type::optional(Type::Float),
                positive_optional(
                    false,
                    "Optional absolute maximum charge power for this battery model. \
                     The effective limit should also respect the installed inverter/device limit.",
                    vec![Value::from(5000.0)],
                ),
            )
            .field(
                "max_discharge_power_w",
                Type::optional(Type::Float),
                positive_optional(
                    false,
                    "Optional absolute maximum discharge power for this battery model. \
                     The effective limit should also respect the installed inverter/device limit.",
                    vec![Value::from(5000.0)],
                ),
            )
            .field(
                "technical_min_soc_percent",
                Type::Float,
                soc_bound(
                    "Manufacturer-defined technical minimum SOC [%], not the user's \
                     operational reserve setting.",
                    5.0,
                ),
            )
            .field(
                "technical_max_soc_percent",
                Type::Float,
                soc_bound(
                    "Manufacturer-defined technical maximum SOC [%], not the user's \
                     operational target setting.",
                    95.0,
                ),
            )
            .field(
                "full_charge_interval_days",
                Type::optional(Type::Float),
                positive_optional(
                    true,
                    "Maximum number of days between two full charges, e.g. the interval \
                     the battery management system needs to recalibrate its state of \
                     charge (typical for LFP) [d]. None if the battery needs no periodic \
                     full charge or the interval is unknown.",
                    vec![Value::None, Value::from(21.0)],
                ),
            )
            .field(
                "full_charge_detect_percentage",
                Type::Int,
                Field::default(Value::from(99_i64))
                    .ge(1)
                    .le(100)
                    .json_schema_extra(extra(
                        "Reported state of charge from which the battery management system \
                     counts as fully charged [%]. Many never report exactly 100 %.",
                        Some(vec![Value::from(99_i64)]),
                    )),
            )
            .field(
                "charge_efficiency",
                Type::Model(Arc::clone(efficiency_curve())),
                described("Charge efficiency curve versus absolute C-rate."),
            )
            .field(
                "discharge_efficiency",
                Type::Model(Arc::clone(efficiency_curve())),
                described("Discharge efficiency curve versus absolute C-rate."),
            )
            .field(
                "units",
                Type::Model(Arc::clone(units())),
                described("Units of axes and limit values."),
            )
            .field(
                "interpolation",
                Type::Enum(Arc::clone(Interpolation::class())),
                Field::default(Interpolation::Bilinear.member()).json_schema_extra(extra(
                    "How to interpolate between grid points: 'bilinear', 'nearest' \
                     or 'none' (exact grid points only).",
                    Some(vec![Value::from("bilinear")]),
                )),
            )
            .field(
                "out_of_range_behavior",
                Type::Enum(Arc::clone(OutOfRangeBehavior::class())),
                Field::default(OutOfRangeBehavior::ClampToNearest.member()).json_schema_extra(
                    extra(
                        "What to do when a query lies outside the axis range but inside \
                         the hard cutoffs: 'clamp_to_nearest' or 'reject'.",
                        Some(vec![Value::from("clamp_to_nearest")]),
                    ),
                ),
            )
            .field(
                "axes",
                Type::Model(Arc::clone(axes())),
                described("Axis breakpoints for both dimensions."),
            )
            .field(
                "charge_limit_crate",
                Type::Model(Arc::clone(charge_discharge_limit_map())),
                described("Maximum charge limit map."),
            )
            .field(
                "discharge_limit_crate",
                Type::Model(Arc::clone(charge_discharge_limit_map())),
                described("Maximum discharge limit map."),
            )
            .field(
                "hard_cutoffs",
                Type::Model(Arc::clone(hard_cutoffs())),
                described("Absolute protection thresholds."),
            )
            .model_validator(
                "current_limits_need_voltage",
                model_after(|model| {
                    let limit = field(model, "units").and_then(|units| field(units, "limit"));
                    let current = limit.and_then(Value::as_str_like) == Some("A");
                    if current && matches!(field(model, "nominal_voltage_v"), Some(Value::None)) {
                        return Err(value_error(
                            "units.limit 'A' needs nominal_voltage_v to convert currents to power",
                        ));
                    }
                    Ok(())
                }),
            )
            .model_validator("grids_match_axes", model_after(grids_match_axes))
            .build()
    })
}

/// `BatteryProfileSettings.grids_match_axes`.
fn grids_match_axes(model: &Value) -> Result<(), eos_pydantic::validate::FnError> {
    let axes = field(model, "axes");
    let length = |name: &str| {
        axes.and_then(|axes| field(axes, name))
            .map_or(0, |v| items(v).len())
    };
    let n_temp = length("temperature_degC");
    let n_soc = length("soc_percent");
    for name in ["charge_limit_crate", "discharge_limit_crate"] {
        let grid = field(model, name)
            .and_then(|map| field(map, "values"))
            .map_or(&[][..], items);
        if grid.len() != n_temp {
            return Err(value_error(format!(
                "{name}: expected {n_temp} rows (temperature), got {}",
                grid.len()
            )));
        }
        for (i, row) in grid.iter().enumerate() {
            if items(row).len() != n_soc {
                return Err(value_error(format!(
                    "{name}: row {i} expected {n_soc} columns (SOC), got {}",
                    items(row).len()
                )));
            }
        }
    }
    let soc = |name: &str| field(model, name).and_then(float_of).unwrap_or(0.0);
    if soc("technical_min_soc_percent") >= soc("technical_max_soc_percent") {
        return Err(value_error(
            "technical_min_soc_percent must be less than technical_max_soc_percent",
        ));
    }
    Ok(())
}

// --------------------------------------------------------------------------------------
// Typed views of validated documents
// --------------------------------------------------------------------------------------

/// An enum field read by the value of its member.
fn enum_field<T>(model: &Value, name: &str, parse: fn(&str) -> Option<T>) -> Result<T, Error> {
    let text = str_field(model, name)?;
    parse(&text).ok_or_else(|| Error::Undefined(format!("field {name} holds {text:?}")))
}

/// A validated `EfficiencyCurve`.
#[derive(Debug, Clone, PartialEq)]
pub struct EfficiencyCurveDocument {
    /// C-rate breakpoints.
    pub c_rate: Vec<f64>,
    /// Efficiency at each breakpoint.
    pub efficiency: Vec<f64>,
    /// Interpolation between the breakpoints.
    pub interpolation: CurveInterpolation,
    /// Behavior outside the breakpoints.
    pub out_of_range_behavior: OutOfRangeBehavior,
}

impl EfficiencyCurveDocument {
    /// Reads a validated `EfficiencyCurve` instance.
    ///
    /// # Errors
    ///
    /// `Error::Undefined` for a value that validation did not produce.
    pub fn from_value(model: &Value) -> Result<Self, Error> {
        Ok(Self {
            c_rate: floats_field(model, "c_rate")?,
            efficiency: floats_field(model, "efficiency")?,
            interpolation: enum_field(model, "interpolation", CurveInterpolation::from_value)?,
            out_of_range_behavior: enum_field(
                model,
                "out_of_range_behavior",
                OutOfRangeBehavior::from_value,
            )?,
        })
    }

    /// `EfficiencyCurve.lookup`: the reference reading at a C-rate.
    ///
    /// # Errors
    ///
    /// None for a validated document.
    pub fn lookup(&self, c_rate: f64) -> Result<Option<f64>, Error> {
        reference_efficiency_lookup(self, c_rate)
    }
}

/// The cutoffs of a validated `HardCutoffs`.
#[derive(Debug, Clone, PartialEq)]
pub struct HardCutoffsDocument {
    /// Charging is inhibited strictly below.
    pub charge_allowed_below_deg_c: f64,
    /// Charging is inhibited strictly above.
    pub charge_allowed_above_deg_c: f64,
    /// Discharging is inhibited strictly below.
    pub discharge_allowed_below_deg_c: f64,
    /// Discharging is inhibited strictly above.
    pub discharge_allowed_above_deg_c: f64,
}

/// What the algorithms read of a validated `BatteryProfileSettings`.
#[derive(Debug, Clone, PartialEq)]
pub struct BatteryDocument {
    /// `battery_model`.
    pub battery_model: String,
    /// `chemistry`.
    pub chemistry: Option<String>,
    /// `nominal_voltage_v`.
    pub nominal_voltage_v: Option<f64>,
    /// `scale_efficiency_curves`.
    pub scale_efficiency_curves: bool,
    /// `efficiency_reference_capacity_wh`.
    pub efficiency_reference_capacity_wh: Option<Int>,
    /// `nominal_capacity_wh`.
    pub nominal_capacity_wh: Option<f64>,
    /// `max_charge_power_w`.
    pub max_charge_power_w: Option<f64>,
    /// `max_discharge_power_w`.
    pub max_discharge_power_w: Option<f64>,
    /// `technical_min_soc_percent`.
    pub technical_min_soc_percent: f64,
    /// `technical_max_soc_percent`.
    pub technical_max_soc_percent: f64,
    /// `full_charge_interval_days`.
    pub full_charge_interval_days: Option<f64>,
    /// `full_charge_detect_percentage`.
    pub full_charge_detect_percentage: i64,
    /// `charge_efficiency`.
    pub charge_efficiency: EfficiencyCurveDocument,
    /// `discharge_efficiency`.
    pub discharge_efficiency: EfficiencyCurveDocument,
    /// `units.limit`.
    pub limit_unit: String,
    /// `interpolation`.
    pub interpolation: Interpolation,
    /// `out_of_range_behavior`.
    pub out_of_range_behavior: OutOfRangeBehavior,
    /// `axes.temperature_degC`.
    pub temperature_deg_c: Vec<f64>,
    /// `axes.soc_percent`.
    pub soc_percent: Vec<f64>,
    /// `charge_limit_crate.values`.
    pub charge_limit_crate: Vec<Vec<f64>>,
    /// `discharge_limit_crate.values`.
    pub discharge_limit_crate: Vec<Vec<f64>>,
    /// `hard_cutoffs`.
    pub hard_cutoffs: HardCutoffsDocument,
}

/// The rows of a validated `List[List[float]]`.
fn grid_field(model: &Value, name: &str) -> Result<Vec<Vec<f64>>, Error> {
    let map = required(model, name)?;
    let values = required(map, "values")?;
    items(values)
        .iter()
        .map(|row| {
            items(row)
                .iter()
                .map(|item| {
                    float_of(item).ok_or_else(|| Error::Undefined(format!("{name} holds no float")))
                })
                .collect()
        })
        .collect()
}

impl BatteryDocument {
    /// Reads a validated `BatteryProfileSettings` instance.
    ///
    /// # Errors
    ///
    /// `Error::Undefined` for a value that validation did not produce.
    pub fn from_value(model: &Value) -> Result<Self, Error> {
        let axes = required(model, "axes")?;
        let cutoffs = required(model, "hard_cutoffs")?;
        let detect = match required(model, "full_charge_detect_percentage")? {
            Value::Int(int) => int.as_i64(),
            _ => None,
        }
        .ok_or_else(|| Error::Undefined("full_charge_detect_percentage is no int".into()))?;
        Ok(Self {
            battery_model: str_field(model, "battery_model")?,
            chemistry: optional_str_field(model, "chemistry")?,
            nominal_voltage_v: optional_float_field(model, "nominal_voltage_v")?,
            scale_efficiency_curves: bool_field(model, "scale_efficiency_curves")?,
            efficiency_reference_capacity_wh: match required(
                model,
                "efficiency_reference_capacity_wh",
            )? {
                Value::None => None,
                Value::Int(int) => Some(int.clone()),
                _ => {
                    return Err(Error::Undefined(
                        "efficiency_reference_capacity_wh is no int".into(),
                    ));
                }
            },
            nominal_capacity_wh: optional_float_field(model, "nominal_capacity_wh")?,
            max_charge_power_w: optional_float_field(model, "max_charge_power_w")?,
            max_discharge_power_w: optional_float_field(model, "max_discharge_power_w")?,
            technical_min_soc_percent: float_field(model, "technical_min_soc_percent")?,
            technical_max_soc_percent: float_field(model, "technical_max_soc_percent")?,
            full_charge_interval_days: optional_float_field(model, "full_charge_interval_days")?,
            full_charge_detect_percentage: detect,
            charge_efficiency: EfficiencyCurveDocument::from_value(required(
                model,
                "charge_efficiency",
            )?)?,
            discharge_efficiency: EfficiencyCurveDocument::from_value(required(
                model,
                "discharge_efficiency",
            )?)?,
            limit_unit: str_field(required(model, "units")?, "limit")?,
            interpolation: enum_field(model, "interpolation", Interpolation::from_value)?,
            out_of_range_behavior: enum_field(
                model,
                "out_of_range_behavior",
                OutOfRangeBehavior::from_value,
            )?,
            temperature_deg_c: floats_field(axes, "temperature_degC")?,
            soc_percent: floats_field(axes, "soc_percent")?,
            charge_limit_crate: grid_field(model, "charge_limit_crate")?,
            discharge_limit_crate: grid_field(model, "discharge_limit_crate")?,
            hard_cutoffs: HardCutoffsDocument {
                charge_allowed_below_deg_c: float_field(cutoffs, "charge_allowed_below_degC")?,
                charge_allowed_above_deg_c: float_field(cutoffs, "charge_allowed_above_degC")?,
                discharge_allowed_below_deg_c: float_field(
                    cutoffs,
                    "discharge_allowed_below_degC",
                )?,
                discharge_allowed_above_deg_c: float_field(
                    cutoffs,
                    "discharge_allowed_above_degC",
                )?,
            },
        })
    }

    /// `compile_profile(t_step, s_step, **options)`: the store's compile step.
    ///
    /// `options` are the options beyond `t_step` and `s_step`, by name.
    ///
    /// # Errors
    ///
    /// Python's `TypeError` of the call for an option named `self` (the bound method has
    /// its `self`), `TypeError` `Unknown battery profile options: [...]` for any other
    /// option, then those of [`compile_battery_profile`].
    pub fn compile_profile(
        &self,
        t_step: f64,
        s_step: f64,
        options: &[String],
    ) -> Result<BatteryProfile, Error> {
        refuse_self_option("BatteryProfileSettings", options)?;
        if !options.is_empty() {
            return Err(Error::type_error(format!(
                "Unknown battery profile options: {}",
                sorted_names_repr(options)
            )));
        }
        compile_battery_profile(self, t_step, s_step)
    }

    /// `to_limits(t_step, s_step)`: see [`compile_battery_profile`].
    ///
    /// # Errors
    ///
    /// Those of [`compile_battery_profile`].
    pub fn to_limits(&self, t_step: f64, s_step: f64) -> Result<BatteryProfile, Error> {
        compile_battery_profile(self, t_step, s_step)
    }

    /// `precompute_charge_discharge_limit_map`: see [`precompute_limit_maps`].
    ///
    /// # Errors
    ///
    /// Those of [`precompute_limit_maps`].
    pub fn precompute_charge_discharge_limit_map(
        &self,
        t_step: f64,
        s_step: f64,
        apply_cutoffs: bool,
    ) -> Result<
        (
            PrecomputedChargeDischargeLimitMap,
            PrecomputedChargeDischargeLimitMap,
        ),
        Error,
    > {
        precompute_limit_maps(self, t_step, s_step, apply_cutoffs)
    }

    /// `max_charge_crate`: see [`reference_max_charge_crate`].
    ///
    /// # Errors
    ///
    /// Those of [`reference_max_charge_crate`].
    pub fn max_charge_crate(&self, temperature_deg_c: f64, soc: f64) -> Result<Option<f64>, Error> {
        reference_max_charge_crate(self, temperature_deg_c, soc)
    }

    /// `max_discharge_crate`: see [`reference_max_discharge_crate`].
    ///
    /// # Errors
    ///
    /// Those of [`reference_max_discharge_crate`].
    pub fn max_discharge_crate(
        &self,
        temperature_deg_c: f64,
        soc: f64,
    ) -> Result<Option<f64>, Error> {
        reference_max_discharge_crate(self, temperature_deg_c, soc)
    }
}

/// The `TypeError` Python raises when a bound method of `class` gets a keyword `self`.
///
/// # Errors
///
/// `TypeError` `{class}.compile_profile() got multiple values for argument 'self'`.
pub(crate) fn refuse_self_option(class: &str, options: &[String]) -> Result<(), Error> {
    if options.iter().any(|name| name == "self") {
        return Err(Error::type_error(format!(
            "{class}.compile_profile() got multiple values for argument 'self'"
        )));
    }
    Ok(())
}

/// `str(sorted(names))` of a list of str.
pub(crate) fn sorted_names_repr(names: &[String]) -> String {
    let mut sorted: Vec<&String> = names.iter().collect();
    sorted.sort();
    let items: Vec<String> = sorted
        .into_iter()
        .map(|name| Value::Str(name.clone()).repr())
        .collect();
    format!("[{}]", items.join(", "))
}
