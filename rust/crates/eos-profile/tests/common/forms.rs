//! The forms of compiled objects that the targets record (`form`: dataclass fields in
//! order, enum values, tuples as lists).

#![allow(dead_code)] // each test file uses some of them

use eos_numeric::NdArray;
use eos_parity::{Array, Value as Golden};
use eos_profile::batteryprofileruntime::{BatteryProfile, PrecomputedChargeDischargeLimitMap};
use eos_profile::inverterprofile::InverterProfile;
use eos_profile::profilecurve::PrecomputedCurve;

pub fn optional(value: Option<f64>) -> Golden {
    value.map_or(Golden::Null, Golden::Float)
}

pub fn floats(values: &[f64]) -> Golden {
    Golden::List(values.iter().copied().map(Golden::Float).collect())
}

pub fn curve_form(curve: &PrecomputedCurve) -> Golden {
    Golden::map([
        ("x", floats(&curve.x)),
        ("y", floats(&curve.y)),
        ("interpolation", Golden::from(curve.interpolation.value())),
        (
            "out_of_range_behavior",
            Golden::from(curve.out_of_range_behavior.value()),
        ),
        ("slopes", floats(&curve.slopes)),
        ("intercepts", floats(&curve.intercepts)),
        ("midpoints", floats(&curve.midpoints)),
    ])
}

pub fn grid_array(grid: &NdArray<f64>, read_only: bool) -> Golden {
    let array = Array::from_f64(grid.shape(), grid.as_slice());
    Golden::Array(if read_only { array.read_only() } else { array })
}

pub fn map_form(map: &PrecomputedChargeDischargeLimitMap) -> Golden {
    Golden::map([
        (
            "grid",
            grid_array(map.grid.array(), map.grid.is_read_only()),
        ),
        ("t_min", Golden::Float(map.t_min)),
        ("t_step", Golden::Float(map.t_step)),
        ("s_min", Golden::Float(map.s_min)),
        ("s_step", Golden::Float(map.s_step)),
        ("n_temp", Golden::Int(map.n_temp)),
        ("n_soc", Golden::Int(map.n_soc)),
        ("fill", optional(map.fill)),
        ("allowed_min_degC", optional(map.allowed_min_deg_c)),
        ("allowed_max_degC", optional(map.allowed_max_deg_c)),
        ("clamp", Golden::Bool(map.clamp)),
        (
            "points",
            map.points.as_ref().map_or(Golden::Null, |points| {
                Golden::List(
                    points
                        .iter()
                        .map(|&((t, s), limit)| {
                            Golden::List(vec![floats(&[t, s]), Golden::Float(limit)])
                        })
                        .collect(),
                )
            }),
        ),
    ])
}

pub fn maps_form(
    (charge, discharge): (
        PrecomputedChargeDischargeLimitMap,
        PrecomputedChargeDischargeLimitMap,
    ),
) -> Golden {
    Golden::List(vec![map_form(&charge), map_form(&discharge)])
}

/// The form of a compiled battery profile.
pub fn battery_form(profile: &BatteryProfile) -> Golden {
    Golden::map([
        ("battery_model", Golden::Str(profile.battery_model.clone())),
        (
            "chemistry",
            profile.chemistry.clone().map_or(Golden::Null, Golden::Str),
        ),
        ("nominal_voltage_v", optional(profile.nominal_voltage_v)),
        ("max_charge_power_w", optional(profile.max_charge_power_w)),
        (
            "max_discharge_power_w",
            optional(profile.max_discharge_power_w),
        ),
        (
            "technical_min_soc_percent",
            Golden::Float(profile.technical_min_soc_percent),
        ),
        (
            "technical_max_soc_percent",
            Golden::Float(profile.technical_max_soc_percent),
        ),
        (
            "charge_efficiency",
            curve_form(&profile.charge_efficiency.0),
        ),
        (
            "discharge_efficiency",
            curve_form(&profile.discharge_efficiency.0),
        ),
        ("limit_unit", Golden::Str(profile.limit_unit.clone())),
        ("charge_map", map_form(&profile.charge_map)),
        ("discharge_map", map_form(&profile.discharge_map)),
        ("nominal_capacity_wh", optional(profile.nominal_capacity_wh)),
        (
            "full_charge_interval_days",
            optional(profile.full_charge_interval_days),
        ),
        (
            "full_charge_detect_percentage",
            Golden::Int(profile.full_charge_detect_percentage),
        ),
        (
            "efficiency_reference_capacity_wh",
            profile
                .efficiency_reference_capacity_wh
                .as_ref()
                .map_or(Golden::Null, |capacity| {
                    Golden::Int(capacity.as_i64().expect("a recorded int of 64 bits"))
                }),
        ),
        (
            "scale_efficiency_curves",
            Golden::Bool(profile.scale_efficiency_curves),
        ),
    ])
}

/// The form of a compiled inverter profile.
pub fn inverter_form(profile: &InverterProfile) -> Golden {
    Golden::map([
        (
            "inverter_model",
            Golden::Str(profile.inverter_model.clone()),
        ),
        ("nominal_power_w", optional(profile.nominal_power_w)),
        (
            "max_ac_charge_power_w",
            optional(profile.max_ac_charge_power_w),
        ),
        (
            "ac_charge_limits_total_charge",
            Golden::Bool(profile.ac_charge_limits_total_charge),
        ),
        (
            "dc_to_ac_efficiency",
            curve_form(&profile.dc_to_ac_efficiency),
        ),
        (
            "ac_to_dc_efficiency",
            curve_form(&profile.ac_to_dc_efficiency),
        ),
        (
            "power_derating",
            profile
                .power_derating
                .as_ref()
                .map_or(Golden::Null, curve_form),
        ),
        ("standby_power_w", Golden::Float(profile.standby_power_w)),
        (
            "scale_efficiency_curves",
            Golden::Bool(profile.scale_efficiency_curves),
        ),
    ])
}
