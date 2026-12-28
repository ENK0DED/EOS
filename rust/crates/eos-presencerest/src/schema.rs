//! `server/rest/profile.py:get_profile_schema`. Build from the same validation
//! models as PUT. The profile crate declares field metadata but omits class docs.

use eos_http::problem::Raised;
use eos_profile::{
    batteryprofile as battery,
    batteryprofileruntime::Interpolation,
    inverterprofile as inverter,
    profilecurve::{CurveInterpolation, OutOfRangeBehavior},
    profilestore::DocumentType,
};
use eos_pydantic::value::{Dict, Value};
use eos_pydantic_schema::{ClassInfo, Json, Object, Registry, model_json_schema};

pub(crate) fn document(ty: DocumentType) -> Result<Value, Raised> {
    let mut registry = Registry::new();
    registry.model(ty.class());
    match ty {
        DocumentType::Battery => {
            registry
                .model(battery::units())
                .model(battery::axes())
                .model(battery::efficiency_curve())
                .model(battery::charge_discharge_limit_map())
                .model(battery::hard_cutoffs());
            registry.enum_class(
                Interpolation::class(),
                ClassInfo::new(
                    "akkudoktoreos.devices.profile.batteryprofileruntime",
                    "Interpolation",
                    doc("Interpolation"),
                ),
            );
            for class in [CurveInterpolation::class(), OutOfRangeBehavior::class()] {
                registry.enum_class(
                    class,
                    ClassInfo::new(
                        "akkudoktoreos.devices.profile.profilecurve",
                        &class.name,
                        doc(&class.name),
                    ),
                );
            }
        }
        DocumentType::Inverter => {
            registry
                .model(inverter::inverter_efficiency_curve())
                .model(inverter::power_derating_curve());
        }
    }
    let generated = model_json_schema(&registry, ty.class(), &Default::default())
        .map_err(|e| Raised::other("SchemaError", &e.error.to_string()))?;
    let mut schema = generated.schema;
    describe(&mut schema);
    if let Some(Json::Object(definitions)) = schema.get_mut("$defs") {
        for (_, definition) in definitions.iter_mut() {
            if let Json::Object(model) = definition {
                describe(model);
            }
        }
    }
    Ok(value(Json::Object(schema)))
}

// Pydantic sorts schema keys except inside "properties" and "default".
fn describe(model: &mut Object) {
    if !model.contains("description")
        && let Some(description) = model.get("title").and_then(Json::as_str).and_then(doc)
    {
        model.insert("description", Json::from(description));
        let mut entries = std::mem::take(model).into_entries();
        entries.sort_by(|a, b| a.0.cmp(&b.0));
        *model = Object::of(entries);
    }
}

fn value(json: Json) -> Value {
    match json {
        Json::Null => Value::None,
        Json::Bool(v) => Value::Bool(v),
        Json::Int(v) => Value::Int(v),
        Json::Float(v) => Value::Float(v),
        Json::Str(v) => Value::Str(v),
        Json::Array(v) => Value::List(v.into_iter().map(value).collect()),
        Json::Object(v) => Value::Dict(Dict::from_str_pairs(
            v.into_entries()
                .into_iter()
                .map(|(k, v)| (k, value(v)))
                .collect(),
        )),
    }
}

// Class docstrings of devices/profile/{batteryprofile,batteryprofileruntime,inverterprofile,profilecurve}.py.
fn doc(name: &str) -> Option<&'static str> {
    Some(match name {
        "Interpolation" => {
            r#"Strategy used to interpolate between grid points of a limit map.

Attributes:
    BILINEAR: Interpolate linearly along both axes.
    NEAREST: Snap to the nearest grid point.
    NONE: Only exact grid points yield a value; anything else yields
        None."#
        }
        "Units" => {
            r#"Units of the axes and of the limit values in a limit table.

The units describe how to interpret the numbers in Axes and ChargeDischargeLimitMap.
They do not affect the interpolation itself; they only tell the controller
how to convert the resulting limit into power or current before applying
it."#
        }
        "EfficiencyCurve" => {
            r#"Battery charge or discharge efficiency as a function of C-rate.

Unless the profile sets an efficiency reference capacity, C-rate uses the capacity
configured on the device if set, else the nominal capacity of the profile.
Efficiency is expressed as a fraction in the range (0, 1]."#
        }
        "Axes" => {
            r#"Breakpoints of the temperature and SOC axes of a limit table.

Both axes must be strictly increasing. The rows of a ChargeDischargeLimitMap align with
temperature_degC and its columns align with soc_percent."#
        }
        "ChargeDischargeLimitMap" => {
            r#"Two-dimensional grid of non-negative charge or discharge limits.

The grid is indexed by temperature along rows and by SOC along columns,
matching the breakpoints of Axes. Values are in the unit declared by
Units."#
        }
        "HardCutoffs" => {
            r#"Absolute temperature thresholds that override the limit maps.

Outside these bounds the controller must inhibit the operation entirely,
regardless of the interpolated limit map value. Charge and discharge
bounds are independent and may differ."#
        }
        "BatteryProfileSettings" => {
            r#"Temperature- and SOC-dependent charge/discharge limits for a battery.

This profile holds model-specific operating characteristics: charge and
discharge power-limit maps, efficiency curves, technical SOC bounds, hard
temperature cutoffs, optional absolute power limits, an optional nominal
voltage and the nominal capacity. It is the configuration object read by an
AkkudoktorEOS device controller to constrain a battery or hybrid inverter at
the current operating point, and by the simulation to model the same limits.

A profile contains every value the computation uses. The one exception is
the nominal capacity of a generic profile: its limits are C-rates that scale
with any capacity, so it may leave the capacity out. The battery device then
has to provide the capacity in its ``profile_adjustment``. Unknown keys are
rejected.

The caller should not query this document directly. Use
``get_profile_store().get(BatteryProfileSettings, name)`` (or the delegate
``from_profile_name``) to obtain a precomputed BatteryProfile object instead.

Attributes:
    schema_version: Version of the JSON document format.
    battery_model: Model name of the battery pack.
    chemistry: Cell chemistry, if relevant for interpretation.
    nominal_voltage_v: Nominal voltage, if known.
    nominal_capacity_wh: Nominal capacity of the battery model, None for a
        generic profile.
    max_charge_power_w: Optional absolute model charge-power limit.
    max_discharge_power_w: Optional absolute model discharge-power limit.
    technical_min_soc_percent: Manufacturer-defined lower SOC limit.
    technical_max_soc_percent: Manufacturer-defined upper SOC limit.
    full_charge_interval_days: Maximum number of days between two full
        charges (SoC recalibration), None if not needed or unknown.
    full_charge_detect_percentage: Reported SOC from which the battery
        counts as fully charged.
    charge_efficiency: Charge-efficiency curve versus C-rate.
    discharge_efficiency: Discharge-efficiency curve versus C-rate.
    units: Units of the axes and of the limit values.
    interpolation: Interpolation strategy between grid points.
    out_of_range_behavior: Behavior for queries outside the axis range
        but inside the hard cutoffs.
    axes: Shared axis breakpoints.
    charge_limit_crate: Grid of maximum charge limits.
    discharge_limit_crate: Grid of maximum discharge limits.
    hard_cutoffs: Absolute thresholds that override the maps."#
        }
        "InverterEfficiencyCurve" => {
            r#"Conversion efficiency of an inverter over its load fraction.

The load fraction is the AC power of the conversion relative to the nominal
power of the inverter. The efficiency is read linearly between the
breakpoints and held at the end values beyond them."#
        }
        "PowerDeratingCurve" => {
            r#"Allowed fraction of the nominal power of an inverter over the ambient temperature.

The fraction is read linearly between the breakpoints and held at the end
values beyond them."#
        }
        "InverterProfileSettings" => {
            r#"Technical data of an inverter model.

A profile contains every value the computation uses. The one exception is
the nominal power of a generic profile: its efficiency curves are given over
the load fraction, which scales with any nominal power, so it may leave the
nominal power out. The inverter device then has to provide it in its
``profile_adjustment``. Unknown keys are rejected.

Use ``get_profile_store().get(InverterProfileSettings, name)`` to obtain the
compiled ``InverterProfile``.

Attributes:
    schema_version: Version of the JSON document format.
    inverter_model: Model name of the inverter.
    nominal_power_w: Nominal AC power of the model, None for a generic
        profile.
    max_ac_charge_power_w: AC charge power limit of the model.
    ac_charge_limits_total_charge: Whether the AC charge power limit also
        limits PV charging of the battery.
    dc_to_ac_efficiency: DC→AC efficiency curve over the load fraction.
    ac_to_dc_efficiency: AC→DC efficiency curve over the load fraction.
    power_derating: Optional power derating over the ambient temperature."#
        }
        "CurveInterpolation" => {
            r#"Interpolation strategy of a one-dimensional curve.

Attributes:
    LINEAR: Interpolate linearly between neighbouring breakpoints.
    NEAREST: Take the value of the nearest breakpoint; a query exactly
        between two breakpoints takes the lower one.
    NONE: Only exact breakpoints yield a value; anything else yields None."#
        }
        "OutOfRangeBehavior" => {
            r#"Behavior when a query lies outside the axis range but inside cutoffs.

Attributes:
    CLAMP_TO_NEAREST: Return the value at the nearest edge.
    REJECT: Return None for the out-of-range query."#
        }
        _ => return None,
    })
}
