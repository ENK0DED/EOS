//! Replays the golden cases of `parity/targets/devsettingsbattery.py`: the battery settings,
//! the resolution functions, the methods and the measured operating point.
//!
//! The stub profiles of the cases are rebuilt from the case `stub_profiles`. Their limit
//! maps follow `StubLimitMap` of the target; their efficiency curves are the
//! `PrecomputedEfficiencyCurve` of `eos-profile`, as in the target.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use common::Registry;
use common::golden::*;
use eos_devsettings::batteryresolution::{
    BatteryError, BatteryFullCharge, BatteryOperatingParameters, BatteryOperatingPoint,
    BatteryPowerCurves, BatterySettings, profile_limit_to_power_w, profile_peak_power_w,
    resolve_battery_parameters, resolve_battery_parameters_without_profile,
    resolve_battery_power_curves, resolve_full_charge, resolve_nominal_capacity_wh,
    resolve_soc_range,
};
use eos_devsettings::batterysettings::{
    BatteryDevice, batteries_common_settings, battery_capacity_estimation_settings,
    battery_profile_adjustment,
};
use eos_devsettings::profile::{BatteryProfile, BatteryProfileStore, Curve, ProfileError};
use eos_models::storage::StorageParams;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_profile::batteryprofileruntime::PrecomputedEfficiencyCurve;
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::serialize::{DumpOptions, model_dump_json_mode};
use eos_pydantic::value::{Dict, Int, Value};

// ---------------------------------------------------------------------------
// Stub profiles
// ---------------------------------------------------------------------------

/// `StubLimitMap` of the target.
struct StubMap {
    t_min: f64,
    t_max: f64,
    values: Vec<Option<f64>>,
    /// `[class, message]` of the exception a lookup within the range raises.
    raises: Option<(String, String)>,
}

impl StubMap {
    fn lookup(&self, temperature_degc: f64, soc_percent: f64) -> Result<Option<f64>, ProfileError> {
        if !(self.t_min <= temperature_degc && temperature_degc <= self.t_max) {
            return Ok(None);
        }
        if let Some((class, message)) = &self.raises {
            return Err(ProfileError {
                class: class.clone(),
                message: message.clone(),
            });
        }
        // int(soc) truncates; NaN and the infinities raise.
        if soc_percent.is_nan() {
            return Err(ProfileError {
                class: "ValueError".into(),
                message: "cannot convert float NaN to integer".into(),
            });
        }
        if soc_percent.is_infinite() {
            return Err(ProfileError {
                class: "OverflowError".into(),
                message: "cannot convert float infinity to integer".into(),
            });
        }
        // min(max(int(soc), 0), 100): 0 ... 100 after the clamp.
        let index =
            eos_numeric::py::min(eos_numeric::py::max(soc_percent.trunc(), 0.0), 100.0) as usize;
        self.values.get(index).copied().ok_or_else(|| ProfileError {
            class: "IndexError".into(),
            message: "list index out of range".into(),
        })
    }
}

struct StubProfile {
    battery_model: String,
    limit_unit: String,
    nominal_voltage_v: Option<f64>,
    nominal_capacity_wh: Option<f64>,
    max_charge_power_w: Option<f64>,
    max_discharge_power_w: Option<f64>,
    technical_min_soc_percent: f64,
    technical_max_soc_percent: f64,
    full_charge_interval_days: Option<f64>,
    full_charge_detect_percentage: i64,
    charge_map: StubMap,
    discharge_map: StubMap,
    charge_efficiency: PrecomputedEfficiencyCurve,
    discharge_efficiency: PrecomputedEfficiencyCurve,
    efficiency_reference_capacity_wh: Option<Int>,
    scale_efficiency_curves: bool,
}

impl BatteryProfile for StubProfile {
    fn battery_model(&self) -> &str {
        &self.battery_model
    }
    fn limit_unit(&self) -> &str {
        &self.limit_unit
    }
    fn nominal_voltage_v(&self) -> Option<f64> {
        self.nominal_voltage_v
    }
    fn nominal_capacity_wh(&self) -> Option<f64> {
        self.nominal_capacity_wh
    }
    fn max_charge_power_w(&self) -> Option<f64> {
        self.max_charge_power_w
    }
    fn max_discharge_power_w(&self) -> Option<f64> {
        self.max_discharge_power_w
    }
    fn technical_min_soc_percent(&self) -> f64 {
        self.technical_min_soc_percent
    }
    fn technical_max_soc_percent(&self) -> f64 {
        self.technical_max_soc_percent
    }
    fn full_charge_interval_days(&self) -> Option<f64> {
        self.full_charge_interval_days
    }
    fn full_charge_detect_percentage(&self) -> i64 {
        self.full_charge_detect_percentage
    }
    fn efficiency_reference_capacity_wh(&self) -> Option<Int> {
        self.efficiency_reference_capacity_wh.clone()
    }
    fn scale_efficiency_curves(&self) -> bool {
        self.scale_efficiency_curves
    }
    fn max_charge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError> {
        self.charge_map.lookup(temperature_degc, soc_percent)
    }
    fn max_discharge_crate(
        &self,
        temperature_degc: f64,
        soc_percent: f64,
    ) -> Result<Option<f64>, ProfileError> {
        self.discharge_map.lookup(temperature_degc, soc_percent)
    }
    fn charge_efficiency(&self) -> &dyn Curve {
        &self.charge_efficiency
    }
    fn discharge_efficiency(&self) -> &dyn Curve {
        &self.discharge_efficiency
    }
}

type Stored = Result<Arc<dyn BatteryProfile>, ProfileError>;

/// The stub store: `FileNotFoundError` for a name it does not hold.
struct StubStore(HashMap<String, Stored>);

impl BatteryProfileStore for StubStore {
    fn get(&self, name: &str) -> Result<Arc<dyn BatteryProfile>, ProfileError> {
        match self.0.get(name) {
            Some(stored) => stored.clone(),
            None => Err(ProfileError {
                class: "FileNotFoundError".into(),
                message: format!("No battery profile '{name}'."),
            }),
        }
    }
}

fn stub_map(golden: &Golden) -> StubMap {
    StubMap {
        t_min: float(golden, "t_min"),
        t_max: float(golden, "t_max"),
        values: golden
            .get("values")
            .and_then(Golden::as_list)
            .expect("values")
            .iter()
            .map(optional)
            .collect(),
        raises: golden.get("raises").ok().map(|raises| {
            let text = |index: usize| {
                raises.as_list().expect("[class, message]")[index]
                    .as_str()
                    .expect("a text")
                    .to_owned()
            };
            (text(0), text(1))
        }),
    }
}

fn stub_profile(golden: &Golden) -> StubProfile {
    let text = |key: &str| {
        golden
            .get(key)
            .and_then(Golden::as_str)
            .expect("a str")
            .to_owned()
    };
    StubProfile {
        battery_model: text("battery_model"),
        limit_unit: text("limit_unit"),
        nominal_voltage_v: optional_at(golden, "nominal_voltage_v"),
        nominal_capacity_wh: optional_at(golden, "nominal_capacity_wh"),
        max_charge_power_w: optional_at(golden, "max_charge_power_w"),
        max_discharge_power_w: optional_at(golden, "max_discharge_power_w"),
        technical_min_soc_percent: float(golden, "technical_min_soc_percent"),
        technical_max_soc_percent: float(golden, "technical_max_soc_percent"),
        full_charge_interval_days: optional_at(golden, "full_charge_interval_days"),
        full_charge_detect_percentage: golden
            .get("full_charge_detect_percentage")
            .and_then(Golden::as_i64)
            .expect("an int"),
        charge_map: stub_map(golden.get("charge_map").expect("a map")),
        discharge_map: stub_map(golden.get("discharge_map").expect("a map")),
        charge_efficiency: efficiency_curve(golden.get("charge_efficiency").expect("a curve")),
        discharge_efficiency: efficiency_curve(
            golden.get("discharge_efficiency").expect("a curve"),
        ),
        efficiency_reference_capacity_wh: {
            let capacity = golden
                .get("efficiency_reference_capacity_wh")
                .expect("a capacity");
            (!capacity.is_null()).then(|| Int::from(capacity.as_i64().expect("an int")))
        },
        scale_efficiency_curves: golden
            .get("scale_efficiency_curves")
            .and_then(Golden::as_bool)
            .expect("a bool"),
    }
}

fn store() -> Arc<StubStore> {
    static STORE: OnceLock<Arc<StubStore>> = OnceLock::new();
    Arc::clone(STORE.get_or_init(|| {
        let case = Case::load("devsettings/battery/stub_profiles").expect("the stub profiles");
        let call = &case.calls[0];
        call.skip("the data of the stub store; the test stub_profiles compares it");
        let result = call.result().expect("profiles");
        let mut profiles = HashMap::new();
        for (name, spec) in result.as_map().expect("a map") {
            let stored: Stored = match spec {
                Golden::List(error) => Err(ProfileError {
                    class: error[0].as_str().expect("a class").to_owned(),
                    message: error[1].as_str().expect("a message").to_owned(),
                }),
                spec => Ok(Arc::new(stub_profile(spec)) as Arc<dyn BatteryProfile>),
            };
            profiles.insert(name.clone(), stored);
        }
        Arc::new(StubStore(profiles))
    }))
}

/// `_efficiency_curve` of the target.
fn efficiency_curve(golden: &Golden) -> PrecomputedEfficiencyCurve {
    PrecomputedEfficiencyCurve(precomputed_curve(golden))
}

fn map_value(map: &StubMap) -> Golden {
    let mut entries = vec![
        ("t_min", Golden::Float(map.t_min)),
        ("t_max", Golden::Float(map.t_max)),
        (
            "values",
            Golden::List(map.values.iter().map(|v| null_or(*v)).collect()),
        ),
    ];
    if let Some((class, message)) = &map.raises {
        entries.push((
            "raises",
            Golden::List(vec![
                Golden::from(class.as_str()),
                Golden::from(message.as_str()),
            ]),
        ));
    }
    Golden::map(entries)
}

/// The stub profiles as the loader read them, in the form of the case.
#[test]
fn stub_profiles() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/battery/stub_profiles")?.calls {
        let expected = call.result().expect("profiles").as_map()?;
        let mut profiles: Vec<(String, Golden)> = Vec::new();
        for name in expected.keys() {
            let value = match store().0.get(name).expect("a stored profile") {
                Err(error) => Golden::List(vec![
                    Golden::Str(error.class.clone()),
                    Golden::Str(error.message.clone()),
                ]),
                Ok(_) => {
                    let p = stub_profile(&expected[name.as_str()]);
                    Golden::map([
                        ("battery_model", Golden::Str(p.battery_model.clone())),
                        ("limit_unit", Golden::Str(p.limit_unit.clone())),
                        ("nominal_voltage_v", null_or(p.nominal_voltage_v)),
                        ("nominal_capacity_wh", null_or(p.nominal_capacity_wh)),
                        ("max_charge_power_w", null_or(p.max_charge_power_w)),
                        ("max_discharge_power_w", null_or(p.max_discharge_power_w)),
                        (
                            "technical_min_soc_percent",
                            Golden::Float(p.technical_min_soc_percent),
                        ),
                        (
                            "technical_max_soc_percent",
                            Golden::Float(p.technical_max_soc_percent),
                        ),
                        (
                            "full_charge_interval_days",
                            null_or(p.full_charge_interval_days),
                        ),
                        (
                            "full_charge_detect_percentage",
                            Golden::Int(p.full_charge_detect_percentage),
                        ),
                        ("charge_map", map_value(&p.charge_map)),
                        ("discharge_map", map_value(&p.discharge_map)),
                        ("charge_efficiency", curve_value(&p.charge_efficiency.0)),
                        (
                            "discharge_efficiency",
                            curve_value(&p.discharge_efficiency.0),
                        ),
                        (
                            "efficiency_reference_capacity_wh",
                            p.efficiency_reference_capacity_wh
                                .as_ref()
                                .map_or(Golden::Null, int_value),
                        ),
                        (
                            "scale_efficiency_curves",
                            Golden::Bool(p.scale_efficiency_curves),
                        ),
                    ])
                }
            };
            profiles.push((name.clone(), value));
        }
        report.add(call.compare_result(Golden::map(profiles)));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

fn settings_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| batteries_common_settings(store()))
}

/// The class of a model field of the settings.
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            &battery_profile_adjustment(),
            &battery_capacity_estimation_settings(),
        ]);
        registry.add(&[settings_class()]);
        registry
    })
}

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate("devsettings/battery/validate", registry())
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/battery/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/battery/dump", registry())
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("devsettings/battery/describe", registry())
}

// ---------------------------------------------------------------------------
// Arguments and outcomes
// ---------------------------------------------------------------------------

fn instance(call: &Call, key: &str) -> Value {
    let data = plain(call.arg(key).expect("a document"));
    model_validate(settings_class(), &data, None).expect("valid settings")
}

fn model(value: &Value) -> &eos_pydantic::value::ModelInstance {
    match value {
        Value::Model(model) => model,
        _ => panic!("not a model"),
    }
}

fn settings(call: &Call) -> BatterySettings {
    let value = instance(call, "document");
    let mut settings = BatterySettings::from_instance(model(&value)).expect("settings");
    if let Ok(update) = call.arg("update")
        && !update.is_null()
    {
        for (key, value) in update.as_map().expect("a map") {
            let value = value.as_i64().expect("an int");
            match key.as_str() {
                "min_soc_percentage" => settings.min_soc_percentage = value,
                "max_soc_percentage" => settings.max_soc_percentage = value,
                other => panic!("no update of {other}"),
            }
        }
    }
    settings
}

fn device(call: &Call) -> BatteryDevice {
    let value = instance(call, "document");
    BatteryDevice::new(model(&value), store()).expect("a device")
}

fn profile(call: &Call) -> Option<Arc<dyn BatteryProfile>> {
    let name = call.arg("profile").expect("a profile");
    (!name.is_null()).then(|| {
        store()
            .get(name.as_str().expect("a name"))
            .unwrap_or_else(|_| panic!("a stub profile"))
    })
}

fn point_of(golden: &Golden) -> Option<BatteryOperatingPoint> {
    if golden.is_null() {
        return None;
    }
    let map = golden.as_map().expect("a map");
    let mut point = BatteryOperatingPoint::default();
    for (key, value) in map {
        match key.as_str() {
            "temperature_degC" => point.temperature_degc = value.as_f64().expect("a float"),
            "soc_factor" => point.soc_factor = value.as_f64().expect("a float"),
            "charge_power_w" => point.charge_power_w = optional(value),
            "discharge_power_w" => point.discharge_power_w = optional(value),
            other => panic!("no point field {other}"),
        }
    }
    Some(point)
}

fn point(call: &Call) -> Option<BatteryOperatingPoint> {
    point_of(call.arg("point").expect("a point"))
}

fn parameters_value(p: &BatteryOperatingParameters) -> Golden {
    Golden::map([
        ("temperature_degC", Golden::Float(p.temperature_degc)),
        ("soc_factor", Golden::Float(p.soc_factor)),
        ("capacity_wh", int_value(&p.capacity_wh)),
        ("charging_efficiency", Golden::Float(p.charging_efficiency)),
        (
            "discharging_efficiency",
            Golden::Float(p.discharging_efficiency),
        ),
        ("max_charge_power_w", Golden::Float(p.max_charge_power_w)),
        (
            "max_discharge_power_w",
            Golden::Float(p.max_discharge_power_w),
        ),
        ("min_soc_percentage", Golden::Int(p.min_soc_percentage)),
        ("max_soc_percentage", Golden::Int(p.max_soc_percentage)),
        (
            "profile",
            p.profile.as_ref().map_or(Golden::Null, |profile| {
                Golden::Str(profile.battery_model().to_owned())
            }),
        ),
    ])
}

/// An int as the target writes it: a number in 64 bits, else `["int", "<decimal>"]`.
fn int_value(int: &Int) -> Golden {
    match int {
        Int::Small(small) => Golden::Int(*small),
        Int::Big(big) => Golden::List(vec![
            Golden::Str("int".into()),
            Golden::Str(big.to_string()),
        ]),
    }
}

fn full_charge_value(full: &BatteryFullCharge) -> Golden {
    Golden::map([
        ("interval_days", null_or(full.interval_days)),
        ("soc_percentage", Golden::Int(full.soc_percentage)),
        ("detect_percentage", Golden::Int(full.detect_percentage)),
    ])
}

fn curves_value(c: &BatteryPowerCurves) -> Golden {
    {
        Golden::map([
            ("temperature_degC", Golden::Float(c.temperature_degc)),
            (
                "charge_power_limit_w_by_soc",
                floats(&c.charge_power_limit_w_by_soc),
            ),
            (
                "discharge_power_limit_w_by_soc",
                floats(&c.discharge_power_limit_w_by_soc),
            ),
            ("max_charge_power_w", Golden::Float(c.max_charge_power_w)),
            (
                "max_discharge_power_w",
                Golden::Float(c.max_discharge_power_w),
            ),
            (
                "charging_efficiency_curve",
                points(c.charging_efficiency_curve.as_ref()),
            ),
            (
                "discharging_efficiency_curve",
                points(c.discharging_efficiency_curve.as_ref()),
            ),
        ])
    }
}

fn storage_value(s: &StorageParams) -> Golden {
    let table = |values: &Option<Vec<f64>>| values.as_deref().map_or(Golden::Null, floats);
    Golden::map([
        ("capacity_wh", Golden::Float(s.capacity_wh)),
        ("initial_soc_pct", Golden::Float(s.initial_soc_pct)),
        ("min_soc_pct", Golden::Float(s.min_soc_pct)),
        ("max_soc_pct", Golden::Float(s.max_soc_pct)),
        ("charging_efficiency", Golden::Float(s.charging_efficiency)),
        (
            "discharging_efficiency",
            Golden::Float(s.discharging_efficiency),
        ),
        ("max_charge_power_w", Golden::Float(s.max_charge_power_w)),
        (
            "max_discharge_power_w",
            Golden::Float(s.max_discharge_power_w),
        ),
        ("lcos_per_kwh", Golden::Float(s.lcos_per_kwh)),
        ("charge_rates", floats(&s.charge_rates)),
        ("peak_shaving", Golden::Bool(s.peak_shaving)),
        ("charge_power_step_w", null_or(s.charge_power_step_w)),
        (
            "charge_power_limit_w_by_soc",
            table(&s.charge_power_limit_w_by_soc),
        ),
        (
            "discharge_power_limit_w_by_soc",
            table(&s.discharge_power_limit_w_by_soc),
        ),
        (
            "charging_efficiency_curve",
            points(s.charging_efficiency_curve.as_ref()),
        ),
        (
            "discharging_efficiency_curve",
            points(s.discharging_efficiency_curve.as_ref()),
        ),
        ("is_vehicle", Golden::Bool(s.is_vehicle)),
        ("available", Golden::Null),
        ("discharge_floor_pct", Golden::Null),
        (
            "full_charge_hold_slots",
            Golden::Int(s.full_charge_hold_slots),
        ),
    ])
}

fn replay(
    name: &str,
    mut each: impl FnMut(&Call) -> Result<Golden, BatteryError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(call.compare_outcome(with_logs(|| each(call))));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// Resolution functions
// ---------------------------------------------------------------------------

#[test]
fn resolve_soc_range_cases() -> Result<(), Error> {
    replay("devsettings/battery/resolve_soc_range", |call| {
        let (min, max) = resolve_soc_range(&settings(call), profile(call).as_deref())?;
        Ok(Golden::List(vec![Golden::Int(min), Golden::Int(max)]))
    })
}

#[test]
fn profile_limit_to_power_w_cases() -> Result<(), Error> {
    replay("devsettings/battery/profile_limit_to_power_w", |call| {
        let profile = profile(call).expect("a profile");
        profile_limit_to_power_w(
            float_arg(call, "limit"),
            profile.as_ref(),
            &Int::from(int_arg(call, "capacity_wh")),
        )
        .map(Golden::Float)
    })
}

#[test]
fn resolve_nominal_capacity_wh_cases() -> Result<(), Error> {
    replay("devsettings/battery/resolve_nominal_capacity_wh", |call| {
        let profile = profile(call).expect("a profile");
        resolve_nominal_capacity_wh(&settings(call), profile.as_ref())
            .map(|capacity| int_value(&capacity))
    })
}

#[test]
fn resolve_full_charge_cases() -> Result<(), Error> {
    replay("devsettings/battery/resolve_full_charge", |call| {
        resolve_full_charge(&settings(call), profile(call).as_deref())
            .map(|full| full_charge_value(&full))
    })
}

#[test]
fn resolve_battery_parameters_cases() -> Result<(), Error> {
    replay("devsettings/battery/resolve_battery_parameters", |call| {
        let profile = profile(call).expect("a profile");
        resolve_battery_parameters(
            &settings(call),
            &profile,
            &Int::from(int_arg(call, "capacity_wh")),
            &point(call).expect("a point"),
        )
        .map(|p| parameters_value(&p))
    })
}

#[test]
fn resolve_battery_parameters_without_profile_cases() -> Result<(), Error> {
    replay(
        "devsettings/battery/resolve_battery_parameters_without_profile",
        |call| {
            let (p, defaults) = resolve_battery_parameters_without_profile(
                &settings(call),
                &point(call).expect("a point"),
            );
            Ok(Golden::List(vec![parameters_value(&p), strs(&defaults)]))
        },
    )
}

#[test]
fn profile_peak_power_w_cases() -> Result<(), Error> {
    replay("devsettings/battery/profile_peak_power_w", |call| {
        let profile = profile(call).expect("a profile");
        let (charge, discharge) = profile_peak_power_w(
            profile.as_ref(),
            &Int::from(int_arg(call, "capacity_wh")),
            float_arg(call, "temperature_degC"),
        )?;
        Ok(Golden::List(vec![
            Golden::Float(charge),
            Golden::Float(discharge),
        ]))
    })
}

#[test]
fn resolve_battery_power_curves_cases() -> Result<(), Error> {
    replay("devsettings/battery/resolve_battery_power_curves", |call| {
        let profile = profile(call).expect("a profile");
        resolve_battery_power_curves(
            &settings(call),
            profile.as_ref(),
            &Int::from(int_arg(call, "capacity_wh")),
            float_arg(call, "temperature_degC"),
        )
        .map(|curves| curves_value(&curves))
    })
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

#[test]
fn method_resolve_nominal_capacity_wh() -> Result<(), Error> {
    replay(
        "devsettings/battery/method_resolve_nominal_capacity_wh",
        |call| {
            let capacity = device(call).resolve_nominal_capacity_wh()?;
            Ok(method_value(int_value(&capacity), &[], &[]))
        },
    )
}

#[test]
fn check_profile() -> Result<(), Error> {
    replay("devsettings/battery/check_profile", |call| {
        let (errors, warnings) = device(call).check_profile()?;
        Ok(method_value(
            Golden::List(vec![strs(&errors), strs(&warnings)]),
            &[],
            &[],
        ))
    })
}

#[test]
fn method_resolve_full_charge() -> Result<(), Error> {
    replay("devsettings/battery/method_resolve_full_charge", |call| {
        let full = device(call).resolve_full_charge()?;
        Ok(method_value(full_charge_value(&full), &[], &[]))
    })
}

#[test]
fn resolve_operating_parameters() -> Result<(), Error> {
    replay("devsettings/battery/resolve_operating_parameters", |call| {
        let p = device(call).resolve_operating_parameters(point(call))?;
        Ok(method_value(parameters_value(&p), &[], &[]))
    })
}

#[test]
fn resolve_operating_parameters_or_defaults() -> Result<(), Error> {
    replay(
        "devsettings/battery/resolve_operating_parameters_or_defaults",
        |call| {
            let mut errors = Vec::new();
            let (p, tables) = device(call).resolve_operating_parameters_or_defaults(
                point(call),
                bool_arg(call, "report"),
                bool_arg(call, "technical_soc_range"),
                &mut errors,
            )?;
            Ok(method_value(
                Golden::List(vec![parameters_value(&p), Golden::Bool(tables)]),
                &[],
                &errors,
            ))
        },
    )
}

#[test]
fn resolve_power_curves() -> Result<(), Error> {
    replay("devsettings/battery/resolve_power_curves", |call| {
        let device = device(call);
        let p = device.resolve_operating_parameters(point(call))?;
        let curves = device.resolve_power_curves(&p)?;
        Ok(method_value(curves_value(&curves), &[], &[]))
    })
}

#[test]
fn uses_profile() -> Result<(), Error> {
    replay("devsettings/battery/uses_profile", |call| {
        let text = |key: &str| {
            call.arg(key)
                .and_then(Golden::as_str)
                .expect("a str")
                .to_owned()
        };
        Ok(Golden::Bool(
            device(call).uses_profile(&text("kind"), &text("name")),
        ))
    })
}

#[test]
fn to_storage_params() -> Result<(), Error> {
    replay("devsettings/battery/to_storage_params", |call| {
        let device = device(call);
        let mut errors = Vec::new();
        let point = point(call);
        let mut tables = bool_arg(call, "use_profile_tables");
        let snapshot = match call
            .arg("snapshot")
            .and_then(Golden::as_str)
            .expect("a str")
        {
            "resolved" => Some(device.resolve_operating_parameters(point)?),
            "defaults" => {
                let (p, use_tables) = device.resolve_operating_parameters_or_defaults(
                    point,
                    false,
                    false,
                    &mut errors,
                )?;
                tables = use_tables;
                Some(p)
            }
            _ => None,
        };
        let params = device.to_storage_params(
            snapshot.as_ref(),
            tables,
            float_arg(call, "initial_soc_percentage"),
            bool_arg(call, "is_vehicle"),
            &mut errors,
        )?;
        Ok(method_value(storage_value(&params), &[], &errors))
    })
}

/// The copy of the settings for a vehicle.
#[test]
fn as_vehicle() -> Result<(), Error> {
    let fields_set = |model: &eos_pydantic::value::ModelInstance| {
        let mut names = model.fields_set.clone();
        names.sort();
        strs(&names)
    };
    let profile = |model: &eos_pydantic::value::ModelInstance| {
        Golden::Str(model.get("battery_profile").expect("a profile").str())
    };
    replay("devsettings/battery/as_vehicle", |call| {
        let value = instance(call, "document");
        let settings = model(&value);
        let vehicle = eos_devsettings::batterysettings::as_vehicle(settings);
        let device = BatteryDevice::new(&vehicle, store())?;
        let mut errors = Vec::new();
        let result = match call.arg("call").and_then(Golden::as_str).expect("a call") {
            "fields" => {
                let options = DumpOptions {
                    exclude_unset: true,
                    ..DumpOptions::default()
                };
                let unset = eos_pydantic::serialize::model_dump(
                    &Value::Model(vehicle.clone().into()),
                    &options,
                )
                .expect("a dump");
                Golden::map([
                    ("battery_profile", profile(&vehicle)),
                    ("fields_set", fields_set(&vehicle)),
                    (
                        "original",
                        Golden::List(vec![profile(settings), fields_set(settings)]),
                    ),
                    ("unset", common::encode(&unset)),
                ])
            }
            "parameters_or_defaults" => {
                let (p, tables) = device.resolve_operating_parameters_or_defaults(
                    None,
                    true,
                    true,
                    &mut errors,
                )?;
                Golden::List(vec![parameters_value(&p), Golden::Bool(tables)])
            }
            "effective" => null_or(
                eos_devsettings::batterysettings::reference_resolution(&vehicle, &*store())?
                    .0
                    .map(|p| p.charging_efficiency),
            ),
            other => panic!("no call {other}"),
        };
        Ok(method_value(result, &[], &errors))
    })
}

/// Date times without timezone are local time at the site.
#[test]
fn to_site_datetime() -> Result<(), Error> {
    replay("devsettings/battery/to_site_datetime", |call| {
        let field = call.arg("field").and_then(Golden::as_str).expect("a field");
        let mut data = plain(call.arg("document").expect("a document"));
        if bool_arg(call, "naive_object")
            && let Value::Dict(document) = &mut data
        {
            let text = document.get_str(field).expect("a date time").str();
            let naive = eos_time::isoformat::datetime_fromisoformat(&text).expect("an ISO text");
            document.insert(
                Value::from(field),
                eos_pydantic_time::objects::from_datetime(naive),
            );
        }
        let settings = eos_devsettings::sitetime::validating_with(timezone(call), || {
            model_validate(settings_class(), &data, None).expect("valid settings")
        });
        Ok(moment_value(
            model(&settings).get(field).expect("the field"),
        ))
    })
}

/// The settings of a call of `big_capacity`: the document with the capacity (an int of any
/// size, `["int", "<decimal>"]`) as `profile_adjustment.nominal_capacity_wh`; `None` keeps
/// the document.
fn big_capacity_instance(call: &Call) -> Value {
    let mut data = plain(call.arg("document").expect("a document"));
    let capacity = call.arg("capacity").expect("a capacity");
    if !capacity.is_null()
        && let Value::Dict(document) = &mut data
    {
        let mut adjustment = match document.get_str("profile_adjustment") {
            Some(Value::Dict(adjustment)) => adjustment.clone(),
            _ => Dict::new(),
        };
        adjustment.insert(
            Value::from("nominal_capacity_wh"),
            common::decode(capacity, registry()),
        );
        document.insert(Value::from("profile_adjustment"), Value::Dict(adjustment));
    }
    model_validate(settings_class(), &data, None).expect("valid settings")
}

/// The effective fields that the call `dump` of `big_capacity` includes.
const BIG_CAPACITY_DUMPED: [&str; 5] = [
    "effective_nominal_capacity_wh",
    "effective_max_charge_power_w",
    "effective_max_discharge_power_w",
    "effective_charging_efficiency",
    "effective_discharging_efficiency",
];

/// Capacities beyond 64 bits through the methods and the computed fields.
#[test]
fn big_capacity() -> Result<(), Error> {
    replay("devsettings/battery/big_capacity", |call| {
        let instance = big_capacity_instance(call);
        let device = BatteryDevice::new(model(&instance), store())?;
        let mut errors = Vec::new();
        let result = match call.arg("call").and_then(Golden::as_str).expect("a call") {
            "resolve_nominal_capacity_wh" => int_value(&device.resolve_nominal_capacity_wh()?),
            "resolve_operating_parameters" => {
                parameters_value(&device.resolve_operating_parameters(None)?)
            }
            "resolve_operating_parameters_or_defaults" => {
                let (p, tables) = device.resolve_operating_parameters_or_defaults(
                    None,
                    true,
                    false,
                    &mut errors,
                )?;
                Golden::List(vec![parameters_value(&p), Golden::Bool(tables)])
            }
            "check_profile" => {
                let (found, warnings) = device.check_profile()?;
                Golden::List(vec![strs(&found), strs(&warnings)])
            }
            "resolve_power_curves" => {
                let p = device.resolve_operating_parameters(None)?;
                curves_value(&device.resolve_power_curves(&p)?)
            }
            "to_storage_params" => {
                let p = device.resolve_operating_parameters(None)?;
                storage_value(&device.to_storage_params(
                    Some(&p),
                    true,
                    50.0,
                    false,
                    &mut errors,
                )?)
            }
            "without_profile" => {
                let settings = BatterySettings::from_instance(model(&instance))?;
                let (p, defaults) = resolve_battery_parameters_without_profile(
                    &settings,
                    &BatteryOperatingPoint::default(),
                );
                Golden::List(vec![parameters_value(&p), strs(&defaults)])
            }
            "dump" => {
                let mut include = Dict::new();
                for name in BIG_CAPACITY_DUMPED {
                    include.insert(Value::from(name), Value::Bool(true));
                }
                let options = DumpOptions {
                    include: Some(Value::Dict(include)),
                    ..DumpOptions::default()
                };
                let dumped = model_dump_json_mode(&instance, &options).map_err(|error| {
                    BatteryError::Other {
                        class: error.class.to_owned(),
                        message: error.message,
                    }
                })?;
                common::encode(&dumped)
            }
            other => panic!("no call {other}"),
        };
        Ok(method_value(result, &[], &errors))
    })
}

/// A limit map whose lookup raises a subclass of `ValueError`: the direct resolution raises
/// it, `check_profile` reports it, the reference resolution and the computed fields take the
/// battery for unresolvable.
#[test]
fn lookup_failure() -> Result<(), Error> {
    replay("devsettings/battery/lookup_failure", failure_call)
}

/// A technical maximum SoC of NaN: `math.floor` of it fails the full-charge policy, the
/// reference resolution and the dump of the computed fields.
#[test]
fn full_charge_failure() -> Result<(), Error> {
    replay("devsettings/battery/full_charge_failure", failure_call)
}

/// A call of `LOOKUP_FAILURE_CALLS` of the target.
fn failure_call(call: &Call) -> Result<Golden, BatteryError> {
    let data = plain(call.arg("document").expect("a document"));
    let instance = model_validate(settings_class(), &data, None).expect("valid settings");
    let device = BatteryDevice::new(model(&instance), store())?;
    let result = match call.arg("call").and_then(Golden::as_str).expect("a call") {
        "resolve_operating_parameters" => {
            parameters_value(&device.resolve_operating_parameters(None)?)
        }
        "check_profile" => {
            let (found, warnings) = device.check_profile()?;
            Golden::List(vec![strs(&found), strs(&warnings)])
        }
        "reference_resolution" => {
            let (parameters, full) = eos_devsettings::batterysettings::reference_resolution(
                model(&instance),
                &*store(),
            )?;
            Golden::List(vec![
                parameters.as_ref().map_or(Golden::Null, parameters_value),
                full.as_ref().map_or(Golden::Null, full_charge_value),
            ])
        }
        "dump" => {
            let mut include = Dict::new();
            for name in BIG_CAPACITY_DUMPED {
                include.insert(Value::from(name), Value::Bool(true));
            }
            let options = DumpOptions {
                include: Some(Value::Dict(include)),
                ..DumpOptions::default()
            };
            let dumped =
                model_dump_json_mode(&instance, &options).map_err(|error| BatteryError::Other {
                    class: error.class.to_owned(),
                    message: error.message,
                })?;
            common::encode(&dumped)
        }
        other => panic!("no call {other}"),
    };
    Ok(method_value(result, &[], &[]))
}

// ---------------------------------------------------------------------------
// Measurements
// ---------------------------------------------------------------------------

#[test]
fn measure_operating_point() -> Result<(), Error> {
    replay("devsettings/battery/measure_operating_point", |call| {
        let mut warnings = Vec::new();
        let p = device(call).measure_operating_point(&StubMeasurement(values(call)), &mut warnings);
        let result = Golden::map([
            ("temperature_degC", Golden::Float(p.temperature_degc)),
            ("soc_factor", Golden::Float(p.soc_factor)),
            ("charge_power_w", null_or(p.charge_power_w)),
            ("discharge_power_w", null_or(p.discharge_power_w)),
        ]);
        Ok(method_value(result, &warnings, &[]))
    })
}

#[test]
fn resolve_current_operating_parameters() -> Result<(), Error> {
    replay(
        "devsettings/battery/resolve_current_operating_parameters",
        |call| {
            let mut warnings = Vec::new();
            let p = device(call).resolve_current_operating_parameters(
                &StubMeasurement(values(call)),
                &mut warnings,
            )?;
            Ok(method_value(parameters_value(&p), &warnings, &[]))
        },
    )
}

#[test]
fn resolve_current_operating_parameters_or_defaults() -> Result<(), Error> {
    replay(
        "devsettings/battery/resolve_current_operating_parameters_or_defaults",
        |call| {
            let (mut warnings, mut errors) = (Vec::new(), Vec::new());
            let (p, tables) = device(call).resolve_current_operating_parameters_or_defaults(
                &StubMeasurement(values(call)),
                true,
                bool_arg(call, "technical_soc_range"),
                &mut warnings,
                &mut errors,
            )?;
            Ok(method_value(
                Golden::List(vec![parameters_value(&p), Golden::Bool(tables)]),
                &warnings,
                &errors,
            ))
        },
    )
}

/// `depth` singleton lists around 0.5.
fn nested_rates(depth: usize) -> Value {
    let mut value = Value::Float(0.5);
    for _ in 0..depth {
        value = Value::List(vec![value]);
    }
    value
}

/// Takes a nested value apart level by level: a recursive drop of it would need a stack
/// frame per level.
fn drop_nested(mut value: Value) {
    while let Value::List(mut items) = value {
        value = items.pop().unwrap_or(Value::None);
    }
}

/// A rate list nested far beyond numpy's 64 dimensions gives numpy's `ValueError` from
/// the shape discovery, which stops at the limit, on a thread with a 2 MiB stack.
#[test]
fn deeply_nested_rates_stop_at_the_dimension_limit() {
    let worker = std::thread::Builder::new()
        .stack_size(2 * 1024 * 1024)
        .spawn(|| {
            let value = nested_rates(100_000);
            let outcome = eos_devsettings::numpyarray::array_f64(&value).map(|_| ());
            drop_nested(value);
            outcome
        })
        .expect("a thread");
    let outcome = worker.join().expect("no stack overflow");
    assert_eq!(
        outcome.map_err(|error| error.message().to_owned()),
        Err(
            "setting an array element with a sequence. The requested array would exceed the \
             maximum number of dimension of 64."
                .to_owned()
        )
    );
}

/// `np.sort` and `np.unique` of float64 arrays with both zeros: the port of numpy's sort
/// puts the same zero first, bit for bit.
#[test]
fn np_sort_unique() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/battery/np_sort_unique")?.calls {
        let values: Vec<f64> = match call.arg("values")? {
            Golden::List(items) => items.iter().filter_map(|item| item.as_f64().ok()).collect(),
            _ => Vec::new(),
        };
        let mut sorted = values.clone();
        eos_devsettings::numpysort::sort(&mut sorted);
        let unique = eos_devsettings::numpyarray::unique(
            &eos_devsettings::numpyarray::FloatArray::from_vec(values),
        );
        let floats =
            |values: Vec<f64>| Golden::List(values.into_iter().map(Golden::Float).collect());
        report.add(call.compare_result(Golden::map([
            ("sort", floats(sorted)),
            ("unique", floats(unique)),
        ])));
    }
    report.finish();
    Ok(())
}

/// `repr` and `str` of float64 arrays: numpy's float format and line wrapping.
#[test]
fn np_array_print() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/battery/np_array_print")?.calls {
        let values: Vec<f64> = match call.arg("values")? {
            Golden::List(items) => items.iter().filter_map(|item| item.as_f64().ok()).collect(),
            _ => Vec::new(),
        };
        report.add(call.compare_result(Golden::map([
            (
                "repr",
                Golden::Str(eos_devsettings::numpyprint::array_repr(&values)),
            ),
            (
                "str",
                Golden::Str(eos_devsettings::numpyprint::array_str(&values)),
            ),
        ])));
    }
    report.finish();
    Ok(())
}

/// `BatteriesCommonSettings` is one class per store: an instance validated through one call
/// of the constructor validates through a second call with the same store, as Python
/// returns the instance; a distinct store gets its own class.
#[test]
fn constructor_class_per_store() {
    let first = batteries_common_settings(store());
    let second = batteries_common_settings(store());
    let mut data = Dict::new();
    data.insert(Value::from("device_id"), Value::from("m"));
    let instance = model_validate(&first, &Value::Dict(data), None).expect("valid settings");
    let again = model_validate(&second, &instance, None).expect("the instance validates");
    assert!(matches!(again, Value::Model(_)));
    assert!(Arc::ptr_eq(&first, &second), "one class per store");
    let other = batteries_common_settings(Arc::new(StubStore(HashMap::new())));
    assert!(!Arc::ptr_eq(&first, &other), "distinct stores stay apart");
}
