//! Replays the golden cases of `parity/targets/devsettingsbattery.py`: the battery settings,
//! the resolution functions, the methods and the measured operating point.
//!
//! The stub profiles of the cases are rebuilt from the case `stub_profiles`. Their limit
//! maps follow `StubLimitMap` of the target, their efficiency curves
//! `PrecomputedCurve.from_points` and `lookup` of `devices/profile/profilecurve.py` (a stand-in
//! until `eos-profile` ports them).

mod common;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use common::Registry;
use eos_devsettings::batteryresolution::{
    BatteryError, BatteryFullCharge, BatteryOperatingParameters, BatteryOperatingPoint,
    BatteryPowerCurves, BatterySettings, profile_limit_to_power_w, profile_peak_power_w,
    resolve_battery_parameters, resolve_battery_parameters_without_profile,
    resolve_battery_power_curves, resolve_full_charge, resolve_nominal_capacity_wh,
    resolve_soc_range,
};
use eos_devsettings::batterysettings::{BatteryDevice, batteries_common_settings};
use eos_devsettings::devicemeasurement::MeasurementSource;
use eos_devsettings::profile::{BatteryProfile, BatteryProfileStore, Curve, ProfileError};
use eos_models::storage::StorageParams;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::{ModelClass, Type};
use eos_pydantic::value::{Dict, Value};

// ---------------------------------------------------------------------------
// Stub profiles
// ---------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq)]
enum Interpolation {
    Linear,
    Nearest,
    None,
}

/// `PrecomputedCurve.from_points` and `lookup`.
struct StubCurve {
    x: Vec<f64>,
    y: Vec<f64>,
    interpolation: Interpolation,
    reject: bool,
    slopes: Vec<f64>,
    intercepts: Vec<f64>,
    midpoints: Vec<f64>,
}

impl StubCurve {
    fn from_points(x: Vec<f64>, y: Vec<f64>, interpolation: Interpolation, reject: bool) -> Self {
        let slopes: Vec<f64> = (0..x.len() - 1)
            .map(|i| (y[i + 1] - y[i]) / (x[i + 1] - x[i]))
            .collect();
        let intercepts = (0..slopes.len()).map(|i| y[i] - slopes[i] * x[i]).collect();
        let midpoints = (0..x.len() - 1).map(|i| (x[i] + x[i + 1]) / 2.0).collect();
        Self {
            x,
            y,
            interpolation,
            reject,
            slopes,
            intercepts,
            midpoints,
        }
    }
}

/// `bisect_left` of a sorted slice.
fn bisect_left(values: &[f64], query: f64) -> usize {
    values.partition_point(|value| *value < query)
}

impl Curve for StubCurve {
    fn x(&self) -> &[f64] {
        &self.x
    }

    fn y(&self) -> &[f64] {
        &self.y
    }

    fn lookup(&self, query: f64) -> Option<f64> {
        let last = self.x.len() - 1;
        if query < self.x[0] {
            return if self.reject { None } else { Some(self.y[0]) };
        }
        if query > self.x[last] {
            return if self.reject {
                None
            } else {
                Some(self.y[last])
            };
        }
        match self.interpolation {
            Interpolation::None => {
                let index = bisect_left(&self.x, query);
                (index < self.x.len() && self.x[index] == query).then(|| self.y[index])
            }
            Interpolation::Nearest => Some(self.y[bisect_left(&self.midpoints, query)]),
            Interpolation::Linear => {
                if query == self.x[last] {
                    return Some(self.y[last]);
                }
                // bisect_right(x, query) - 1
                let index = self.x.partition_point(|value| *value <= query) - 1;
                Some(self.slopes[index] * query + self.intercepts[index])
            }
        }
    }
}

/// `StubLimitMap` of the target.
struct StubMap {
    t_min: f64,
    t_max: f64,
    values: Vec<Option<f64>>,
}

impl StubMap {
    fn lookup(&self, temperature_degc: f64, soc_percent: f64) -> Option<f64> {
        if !(self.t_min <= temperature_degc && temperature_degc <= self.t_max) {
            return None;
        }
        // int(soc) truncates; the cases never pass NaN.
        let index = (soc_percent.trunc() as i64).clamp(0, 100);
        self.values[usize::try_from(index).expect("clamped")]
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
    charge_efficiency: StubCurve,
    discharge_efficiency: StubCurve,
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
    fn max_charge_crate(&self, temperature_degc: f64, soc_percent: f64) -> Option<f64> {
        self.charge_map.lookup(temperature_degc, soc_percent)
    }
    fn max_discharge_crate(&self, temperature_degc: f64, soc_percent: f64) -> Option<f64> {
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

fn optional(golden: &Golden) -> Option<f64> {
    (!golden.is_null()).then(|| golden.as_f64().expect("a float"))
}

fn float(golden: &Golden, key: &str) -> f64 {
    golden.get(key).and_then(Golden::as_f64).expect("a float")
}

fn optional_at(golden: &Golden, key: &str) -> Option<f64> {
    optional(golden.get(key).expect("a key"))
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
    }
}

fn floats_at(golden: &Golden, key: &str) -> Vec<f64> {
    golden
        .get(key)
        .and_then(Golden::as_list)
        .expect("a list")
        .iter()
        .map(|value| value.as_f64().expect("a float"))
        .collect()
}

fn stub_curve(golden: &Golden) -> StubCurve {
    let text = |key: &str| {
        golden
            .get(key)
            .and_then(Golden::as_str)
            .expect("a str")
            .to_owned()
    };
    let interpolation = match text("interpolation").as_str() {
        "linear" => Interpolation::Linear,
        "nearest" => Interpolation::Nearest,
        _ => Interpolation::None,
    };
    StubCurve::from_points(
        floats_at(golden, "x"),
        floats_at(golden, "y"),
        interpolation,
        text("out_of_range") == "reject",
    )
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
        charge_efficiency: stub_curve(golden.get("charge_efficiency").expect("a curve")),
        discharge_efficiency: stub_curve(golden.get("discharge_efficiency").expect("a curve")),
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

fn curve_value(curve: &StubCurve) -> Golden {
    let interpolation = match curve.interpolation {
        Interpolation::Linear => "linear",
        Interpolation::Nearest => "nearest",
        Interpolation::None => "none",
    };
    Golden::map([
        ("x", floats(&curve.x)),
        ("y", floats(&curve.y)),
        ("interpolation", Golden::Str(interpolation.into())),
        (
            "out_of_range",
            Golden::Str(
                if curve.reject {
                    "reject"
                } else {
                    "clamp_to_nearest"
                }
                .into(),
            ),
        ),
    ])
}

fn map_value(map: &StubMap) -> Golden {
    Golden::map([
        ("t_min", Golden::Float(map.t_min)),
        ("t_max", Golden::Float(map.t_max)),
        (
            "values",
            Golden::List(map.values.iter().map(|v| null_or(*v)).collect()),
        ),
    ])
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
                        ("charge_efficiency", curve_value(&p.charge_efficiency)),
                        ("discharge_efficiency", curve_value(&p.discharge_efficiency)),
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
fn nested(name: &str) -> Arc<ModelClass> {
    let field = settings_class().field(name).expect("a field");
    let mut annotation = &field.annotation;
    loop {
        match annotation {
            Type::Model(class) => return Arc::clone(class),
            Type::Optional(inner) => annotation = inner,
            _ => panic!("no model field {name}"),
        }
    }
}

fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            &nested("profile_adjustment"),
            &nested("capacity_estimation"),
        ]);
        registry.add_waiting(
            settings_class(),
            &[
                "capacity_estimate",
                "min_soc_deadline_datetime",
                "charge_start_datetime",
                "reserve_soc_time_windows",
            ],
        );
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

/// A document of the function cases: plain JSON data, not the tagged form.
fn plain(golden: &Golden) -> Value {
    match golden {
        Golden::Null => Value::None,
        Golden::Bool(flag) => Value::Bool(*flag),
        Golden::Int(int) => Value::from(*int),
        Golden::Float(float) => Value::Float(*float),
        Golden::Str(text) => Value::from(text.as_str()),
        Golden::List(items) => Value::List(items.iter().map(plain).collect()),
        Golden::Map(map) => Value::Dict(Dict::from_str_pairs(
            map.iter()
                .map(|(key, value)| (key.clone(), plain(value)))
                .collect(),
        )),
        other => panic!("no document value {other:?}"),
    }
}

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

fn null_or(value: Option<f64>) -> Golden {
    value.map_or(Golden::Null, Golden::Float)
}

fn floats(values: &[f64]) -> Golden {
    Golden::List(values.iter().copied().map(Golden::Float).collect())
}

fn points(values: Option<&Vec<(f64, f64)>>) -> Golden {
    values.map_or(Golden::Null, |points| {
        Golden::List(
            points
                .iter()
                .map(|(a, b)| Golden::List(vec![Golden::Float(*a), Golden::Float(*b)]))
                .collect(),
        )
    })
}

fn parameters_value(p: &BatteryOperatingParameters) -> Golden {
    Golden::map([
        ("temperature_degC", Golden::Float(p.temperature_degc)),
        ("soc_factor", Golden::Float(p.soc_factor)),
        ("capacity_wh", Golden::Int(p.capacity_wh)),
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

fn full_charge_value(full: &BatteryFullCharge) -> Golden {
    Golden::map([
        ("interval_days", null_or(full.interval_days)),
        ("soc_percentage", Golden::Int(full.soc_percentage)),
        ("detect_percentage", Golden::Int(full.detect_percentage)),
    ])
}

fn curves_value(curves: Option<&BatteryPowerCurves>) -> Golden {
    curves.map_or(Golden::Null, |c| {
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
    })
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

fn strs(values: &[String]) -> Golden {
    Golden::List(values.iter().cloned().map(Golden::Str).collect())
}

/// `{"result": ..., "logs": [[level, message], ...]}` of a method.
fn method_value(result: Golden, warnings: &[String], errors: &[String]) -> Golden {
    let logs = warnings
        .iter()
        .map(|message| ("WARNING", message))
        .chain(errors.iter().map(|message| ("ERROR", message)))
        .map(|(level, message)| {
            Golden::List(vec![
                Golden::Str(level.into()),
                Golden::Str(message.clone()),
            ])
        })
        .collect();
    Golden::map([("result", result), ("logs", Golden::List(logs))])
}

fn replay(
    name: &str,
    mut each: impl FnMut(&Call) -> Result<Golden, BatteryError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(&format!("devsettings/battery/{name}"))?.calls {
        report.add(call.compare_outcome(each(call)));
    }
    report.finish();
    Ok(())
}

fn int_arg(call: &Call, key: &str) -> i64 {
    call.arg(key).and_then(Golden::as_i64).expect("an int")
}

fn float_arg(call: &Call, key: &str) -> f64 {
    call.arg(key).and_then(Golden::as_f64).expect("a float")
}

fn bool_arg(call: &Call, key: &str) -> bool {
    call.arg(key).and_then(Golden::as_bool).expect("a bool")
}

// ---------------------------------------------------------------------------
// Resolution functions
// ---------------------------------------------------------------------------

#[test]
fn resolve_soc_range_cases() -> Result<(), Error> {
    replay("resolve_soc_range", |call| {
        let (min, max) = resolve_soc_range(&settings(call), profile(call).as_deref())?;
        Ok(Golden::List(vec![Golden::Int(min), Golden::Int(max)]))
    })
}

#[test]
fn profile_limit_to_power_w_cases() -> Result<(), Error> {
    replay("profile_limit_to_power_w", |call| {
        let profile = profile(call).expect("a profile");
        profile_limit_to_power_w(
            float_arg(call, "limit"),
            profile.as_ref(),
            int_arg(call, "capacity_wh"),
        )
        .map(Golden::Float)
    })
}

#[test]
fn resolve_nominal_capacity_wh_cases() -> Result<(), Error> {
    replay("resolve_nominal_capacity_wh", |call| {
        let profile = profile(call).expect("a profile");
        resolve_nominal_capacity_wh(&settings(call), profile.as_ref()).map(Golden::Int)
    })
}

#[test]
fn resolve_full_charge_cases() -> Result<(), Error> {
    replay("resolve_full_charge", |call| {
        resolve_full_charge(&settings(call), profile(call).as_deref())
            .map(|full| full_charge_value(&full))
    })
}

#[test]
fn resolve_battery_parameters_cases() -> Result<(), Error> {
    replay("resolve_battery_parameters", |call| {
        let profile = profile(call).expect("a profile");
        resolve_battery_parameters(
            &settings(call),
            &profile,
            int_arg(call, "capacity_wh"),
            &point(call).expect("a point"),
        )
        .map(|p| parameters_value(&p))
    })
}

#[test]
fn resolve_battery_parameters_without_profile_cases() -> Result<(), Error> {
    replay("resolve_battery_parameters_without_profile", |call| {
        let (p, defaults) = resolve_battery_parameters_without_profile(
            &settings(call),
            &point(call).expect("a point"),
        );
        Ok(Golden::List(vec![parameters_value(&p), strs(&defaults)]))
    })
}

#[test]
fn profile_peak_power_w_cases() -> Result<(), Error> {
    replay("profile_peak_power_w", |call| {
        let profile = profile(call).expect("a profile");
        let (charge, discharge) = profile_peak_power_w(
            profile.as_ref(),
            int_arg(call, "capacity_wh"),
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
    replay("resolve_battery_power_curves", |call| {
        let profile = profile(call).expect("a profile");
        resolve_battery_power_curves(
            &settings(call),
            profile.as_ref(),
            int_arg(call, "capacity_wh"),
            float_arg(call, "temperature_degC"),
        )
        .map(|curves| curves_value(curves.as_ref()))
    })
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

#[test]
fn method_resolve_nominal_capacity_wh() -> Result<(), Error> {
    replay("method_resolve_nominal_capacity_wh", |call| {
        let capacity = device(call).resolve_nominal_capacity_wh()?;
        Ok(method_value(Golden::Int(capacity), &[], &[]))
    })
}

#[test]
fn check_profile() -> Result<(), Error> {
    replay("check_profile", |call| {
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
    replay("method_resolve_full_charge", |call| {
        let full = device(call).resolve_full_charge()?;
        Ok(method_value(full_charge_value(&full), &[], &[]))
    })
}

#[test]
fn resolve_operating_parameters() -> Result<(), Error> {
    replay("resolve_operating_parameters", |call| {
        let p = device(call).resolve_operating_parameters(point(call))?;
        Ok(method_value(parameters_value(&p), &[], &[]))
    })
}

#[test]
fn resolve_operating_parameters_or_defaults() -> Result<(), Error> {
    replay("resolve_operating_parameters_or_defaults", |call| {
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
    })
}

#[test]
fn resolve_power_curves() -> Result<(), Error> {
    replay("resolve_power_curves", |call| {
        let device = device(call);
        let p = device.resolve_operating_parameters(point(call))?;
        let curves = device.resolve_power_curves(&p)?;
        Ok(method_value(curves_value(curves.as_ref()), &[], &[]))
    })
}

#[test]
fn uses_profile() -> Result<(), Error> {
    replay("uses_profile", |call| {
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
    replay("to_storage_params", |call| {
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

// ---------------------------------------------------------------------------
// Measurements
// ---------------------------------------------------------------------------

/// The stub of `get_measurement().key_to_value` followed by `float(value)`.
struct StubMeasurement<'a>(&'a eos_parity::Map);

impl MeasurementSource for StubMeasurement<'_> {
    fn key_to_value(&self, key: &str) -> Result<Option<f64>, String> {
        match self.0.get(key) {
            None | Some(Golden::Null) => Ok(None),
            Some(Golden::Float(value)) => Ok(Some(*value)),
            Some(Golden::Int(value)) => Ok(Some(*value as f64)),
            Some(Golden::Str(text)) => eos_pvlib::pystr::float(text)
                .map(Some)
                .map_err(|error| error.to_string()),
            Some(Golden::List(raise)) => Err(raise[2].as_str().expect("a message").to_owned()),
            Some(other) => panic!("no stub measurement {other:?}"),
        }
    }
}

fn values(call: &Call) -> &eos_parity::Map {
    call.arg("values").and_then(Golden::as_map).expect("values")
}

#[test]
fn measure_operating_point() -> Result<(), Error> {
    replay("measure_operating_point", |call| {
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
    replay("resolve_current_operating_parameters", |call| {
        let mut warnings = Vec::new();
        let p = device(call)
            .resolve_current_operating_parameters(&StubMeasurement(values(call)), &mut warnings)?;
        Ok(method_value(parameters_value(&p), &warnings, &[]))
    })
}

#[test]
fn resolve_current_operating_parameters_or_defaults() -> Result<(), Error> {
    replay("resolve_current_operating_parameters_or_defaults", |call| {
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
    })
}
