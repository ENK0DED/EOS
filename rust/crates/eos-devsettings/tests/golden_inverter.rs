//! Replays the golden cases of `parity/targets/devsettingsinverter.py`: the inverter settings,
//! the resolution functions, the methods and the measured operating point.
//!
//! The stub profile stores of the cases are rebuilt from the case `stub_profiles`. Their
//! curves are the `PrecomputedCurve` of `eos-profile`, or `RaisingCurve` of the target (see
//! `common::golden`); the curves of the adjustment come from the factory of `eos-profile`.

mod common;

use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use common::Registry;
use common::golden::*;
use eos_devsettings::inverterresolution::{
    InverterError, InverterOperatingParameters, InverterOperatingPoint, InverterSettings,
    check_inverter_adjustment, curve_over_max_power, resolve_inverter_parameters,
    resolve_inverter_parameters_without_profile, resolve_nominal_power_w,
};
use eos_devsettings::invertersettings::{
    InverterDevice, inverter_common_settings, inverter_profile_adjustment,
};
use eos_devsettings::profile::{
    Curve, CurveFactory, InverterProfile, InverterProfileStore, ProfileError,
};
use eos_devsettings::profileadapter::PrecomputedCurveFactory;
use eos_models::inverter::InverterParams;
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::model_validate;
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{ModelInstance, Value};

// ---------------------------------------------------------------------------
// Stub stores
// ---------------------------------------------------------------------------

type Stored = Result<Arc<InverterProfile>, ProfileError>;

/// The stub store: `FileNotFoundError` for a name it does not hold.
struct StubStore {
    profiles: HashMap<String, Stored>,
    curves: PrecomputedCurveFactory,
}

impl InverterProfileStore for StubStore {
    fn get(&self, name: &str) -> Result<Arc<InverterProfile>, ProfileError> {
        match self.profiles.get(name) {
            Some(stored) => stored.clone(),
            None => Err(ProfileError {
                class: "FileNotFoundError".into(),
                message: format!("No inverter profile '{name}'."),
            }),
        }
    }

    fn curves(&self) -> &dyn CurveFactory {
        &self.curves
    }
}

fn optional_curve(golden: &Golden) -> Option<Arc<dyn Curve>> {
    (!golden.is_null()).then(|| target_curve(golden))
}

fn text_at(golden: &Golden, key: &str) -> String {
    golden
        .get(key)
        .and_then(Golden::as_str)
        .expect("a str")
        .to_owned()
}

fn bool_at(golden: &Golden, key: &str) -> bool {
    golden.get(key).and_then(Golden::as_bool).expect("a bool")
}

fn stub_profile(golden: &Golden) -> InverterProfile {
    let curve = |key: &str| optional_curve(golden.get(key).expect("a curve"));
    InverterProfile {
        inverter_model: text_at(golden, "inverter_model"),
        nominal_power_w: optional_at(golden, "nominal_power_w"),
        max_ac_charge_power_w: optional_at(golden, "max_ac_charge_power_w"),
        ac_charge_limits_total_charge: bool_at(golden, "ac_charge_limits_total_charge"),
        dc_to_ac_efficiency: curve("dc_to_ac_efficiency").expect("a curve"),
        ac_to_dc_efficiency: curve("ac_to_dc_efficiency").expect("a curve"),
        power_derating: curve("power_derating"),
        standby_power_w: float(golden, "standby_power_w"),
        scale_efficiency_curves: bool_at(golden, "scale_efficiency_curves"),
    }
}

fn stores() -> &'static HashMap<String, Arc<StubStore>> {
    static STORES: OnceLock<HashMap<String, Arc<StubStore>>> = OnceLock::new();
    STORES.get_or_init(|| {
        let case = Case::load("devsettings/inverter/stub_profiles").expect("the stub stores");
        let call = &case.calls[0];
        call.skip("the data of the stub stores; the test stub_profiles compares it");
        let result = call.result().expect("stores");
        let mut stores = HashMap::new();
        for (store, profiles) in result.as_map().expect("a map") {
            let mut stored = HashMap::new();
            for (name, spec) in profiles.as_map().expect("a map") {
                let profile: Stored = match spec {
                    Golden::List(error) => Err(ProfileError {
                        class: error[0].as_str().expect("a class").to_owned(),
                        message: error[1].as_str().expect("a message").to_owned(),
                    }),
                    spec => Ok(Arc::new(stub_profile(spec))),
                };
                stored.insert(name.clone(), profile);
            }
            stores.insert(
                store.clone(),
                Arc::new(StubStore {
                    profiles: stored,
                    curves: PrecomputedCurveFactory,
                }),
            );
        }
        stores
    })
}

fn store_named(name: &str) -> Arc<StubStore> {
    Arc::clone(stores().get(name).expect("a stub store"))
}

fn optional_curve_value(golden: &Golden) -> Golden {
    if golden.is_null() {
        Golden::Null
    } else {
        target_curve_value(golden)
    }
}

/// The stub stores as the loader read them, in the form of the case.
#[test]
fn stub_profiles() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/inverter/stub_profiles")?.calls {
        let expected = call.result().expect("stores").as_map()?;
        let mut stores_value: Vec<(String, Golden)> = Vec::new();
        for (store, profiles) in expected {
            let mut profiles_value: Vec<(String, Golden)> = Vec::new();
            for (name, spec) in profiles.as_map()? {
                let stored = store_named(store).profiles[name.as_str()].clone();
                let value = match stored {
                    Err(error) => Golden::List(vec![
                        Golden::Str(error.class.clone()),
                        Golden::Str(error.message.clone()),
                    ]),
                    Ok(p) => Golden::map([
                        ("inverter_model", Golden::Str(p.inverter_model.clone())),
                        ("nominal_power_w", null_or(p.nominal_power_w)),
                        ("max_ac_charge_power_w", null_or(p.max_ac_charge_power_w)),
                        (
                            "ac_charge_limits_total_charge",
                            Golden::Bool(p.ac_charge_limits_total_charge),
                        ),
                        (
                            "dc_to_ac_efficiency",
                            optional_curve_value(spec.get("dc_to_ac_efficiency")?),
                        ),
                        (
                            "ac_to_dc_efficiency",
                            optional_curve_value(spec.get("ac_to_dc_efficiency")?),
                        ),
                        (
                            "power_derating",
                            optional_curve_value(spec.get("power_derating")?),
                        ),
                        ("standby_power_w", Golden::Float(p.standby_power_w)),
                        (
                            "scale_efficiency_curves",
                            Golden::Bool(p.scale_efficiency_curves),
                        ),
                    ]),
                };
                profiles_value.push((name.clone(), value));
            }
            stores_value.push((store.clone(), Golden::map(profiles_value)));
        }
        report.add(call.compare_result(Golden::map(stores_value)));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// Models
// ---------------------------------------------------------------------------

fn settings_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| inverter_common_settings(store_named("main")))
}

/// The class of a model field of the settings.
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[&inverter_profile_adjustment(), settings_class()]);
        registry
    })
}

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate("devsettings/inverter/validate", registry())
}

/// The registry of `validate_as_base`, with `DevicesBaseSettings`.
fn base_registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            &inverter_profile_adjustment(),
            settings_class(),
            &eos_devsettings::devicebasesettings::devices_base_settings(),
        ]);
        registry
    })
}

/// `DevicesBaseSettings.model_validate` of an `InverterCommonSettings` instance keeps the
/// instance (a subclass), of a dict gives the base class.
#[test]
fn validate_as_base() -> Result<(), Error> {
    let registry = base_registry();
    let base = eos_devsettings::devicebasesettings::devices_base_settings();
    let mut report = Report::new();
    for call in &Case::load("devsettings/inverter/validate_as_base")?.calls {
        let data = common::decode(call.arg("data")?, registry);
        let strict = call.arg("kind")?.as_str()? == "strict";
        let result = eos_pydantic::model::model_validate(&base, &data, strict.then_some(true));
        report.add(call.compare_outcome(common::validation_outcome(result, registry)));
    }
    report.finish();
    Ok(())
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/inverter/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/inverter/dump", registry())
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("devsettings/inverter/describe", registry())
}

// ---------------------------------------------------------------------------
// Arguments and outcomes
// ---------------------------------------------------------------------------

fn instance(call: &Call) -> Value {
    let data = plain(call.arg("document").expect("a document"));
    model_validate(settings_class(), &data, None).expect("valid settings")
}

fn model(value: &Value) -> &ModelInstance {
    match value {
        Value::Model(model) => model,
        _ => panic!("not a model"),
    }
}

fn settings(call: &Call) -> InverterSettings {
    InverterSettings::from_instance(model(&instance(call)))
}

fn device_in(call: &Call, store: &str) -> InverterDevice {
    InverterDevice::new(model(&instance(call)), store_named(store))
}

fn device(call: &Call) -> InverterDevice {
    device_in(call, "main")
}

fn profile(call: &Call) -> Arc<InverterProfile> {
    let name = call
        .arg("profile")
        .and_then(Golden::as_str)
        .expect("a name");
    store_named("main")
        .get(name)
        .unwrap_or_else(|_| panic!("a stub profile"))
}

fn point_of(golden: &Golden) -> Option<InverterOperatingPoint> {
    if golden.is_null() {
        return None;
    }
    let mut point = InverterOperatingPoint::default();
    for (key, value) in golden.as_map().expect("a map") {
        match key.as_str() {
            "temperature_degC" => point.temperature_degc = value.as_f64().expect("a float"),
            other => panic!("no point field {other}"),
        }
    }
    Some(point)
}

fn point_at(call: &Call, key: &str) -> Option<InverterOperatingPoint> {
    point_of(call.arg(key).expect("a point"))
}

fn pairs(values: &[(f64, f64)]) -> Golden {
    points(Some(&values.to_vec()))
}

fn parameters_value(p: &InverterOperatingParameters) -> Golden {
    Golden::map([
        ("temperature_degC", Golden::Float(p.temperature_degc)),
        ("nominal_power_w", Golden::Float(p.nominal_power_w)),
        ("power_fraction", Golden::Float(p.power_fraction)),
        ("max_power_w", Golden::Float(p.max_power_w)),
        (
            "max_ac_charge_power_w",
            Golden::Float(p.max_ac_charge_power_w),
        ),
        (
            "ac_charge_limits_total_charge",
            Golden::Bool(p.ac_charge_limits_total_charge),
        ),
        (
            "dc_to_ac_efficiency_curve",
            pairs(&p.dc_to_ac_efficiency_curve),
        ),
        (
            "ac_to_dc_efficiency_curve",
            pairs(&p.ac_to_dc_efficiency_curve),
        ),
        ("dc_to_ac_efficiency", Golden::Float(p.dc_to_ac_efficiency)),
        ("ac_to_dc_efficiency", Golden::Float(p.ac_to_dc_efficiency)),
        ("standby_power_w", Golden::Float(p.standby_power_w)),
    ])
}

fn inverter_params_value(p: &InverterParams) -> Golden {
    Golden::map([
        ("max_power_w", Golden::Float(p.max_power_w)),
        (
            "battery_index",
            p.battery_index.map_or(Golden::Null, |index| {
                Golden::Int(i64::try_from(index).expect("a small index"))
            }),
        ),
        ("dc_to_ac_efficiency", Golden::Float(p.dc_to_ac_efficiency)),
        ("ac_to_dc_efficiency", Golden::Float(p.ac_to_dc_efficiency)),
        (
            "dc_to_ac_efficiency_curve",
            points(p.dc_to_ac_efficiency_curve.as_ref()),
        ),
        (
            "ac_to_dc_efficiency_curve",
            points(p.ac_to_dc_efficiency_curve.as_ref()),
        ),
        ("max_ac_charge_power_w", null_or(p.max_ac_charge_power_w)),
        (
            "ac_charge_limits_total_charge",
            Golden::Bool(p.ac_charge_limits_total_charge),
        ),
        (
            "dc_to_ac_efficiency_reference_load_fraction",
            Golden::Float(p.dc_to_ac_efficiency_reference_load_fraction),
        ),
        ("standby_power_w", Golden::Float(p.standby_power_w)),
    ])
}

fn replay(
    name: &str,
    mut each: impl FnMut(&Call) -> Result<Golden, InverterError>,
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
fn curve_over_max_power_cases() -> Result<(), Error> {
    replay("devsettings/inverter/curve_over_max_power", |call| {
        let curve = target_curve(call.arg("curve").expect("a curve"));
        curve_over_max_power(curve.as_ref(), float_arg(call, "scale")).map(|p| pairs(&p))
    })
}

#[test]
fn resolve_nominal_power_w_cases() -> Result<(), Error> {
    replay("devsettings/inverter/resolve_nominal_power_w", |call| {
        resolve_nominal_power_w(&settings(call), &profile(call)).map(Golden::Float)
    })
}

#[test]
fn resolve_inverter_parameters_cases() -> Result<(), Error> {
    replay("devsettings/inverter/resolve_inverter_parameters", |call| {
        resolve_inverter_parameters(
            &settings(call),
            &profile(call),
            &point_at(call, "point").expect("a point"),
            bool_arg(call, "allow_zero_power"),
            &PrecomputedCurveFactory,
        )
        .map(|p| parameters_value(&p))
    })
}

#[test]
fn resolve_inverter_parameters_without_profile_cases() -> Result<(), Error> {
    replay(
        "devsettings/inverter/resolve_inverter_parameters_without_profile",
        |call| {
            let (p, defaults) = resolve_inverter_parameters_without_profile(
                &settings(call),
                &point_at(call, "point").expect("a point"),
                &PrecomputedCurveFactory,
            )?;
            Ok(Golden::List(vec![parameters_value(&p), strs(&defaults)]))
        },
    )
}

#[test]
fn check_inverter_adjustment_cases() -> Result<(), Error> {
    replay("devsettings/inverter/check_inverter_adjustment", |call| {
        let nominal_power_w = float_arg(call, "nominal_power_w");
        let parameters = InverterOperatingParameters {
            temperature_degc: 45.0,
            nominal_power_w,
            power_fraction: 1.0,
            max_power_w: nominal_power_w,
            max_ac_charge_power_w: nominal_power_w,
            ac_charge_limits_total_charge: false,
            dc_to_ac_efficiency_curve: vec![(0.0, 1.0), (1.0, 1.0)],
            ac_to_dc_efficiency_curve: vec![(0.0, 1.0), (1.0, 1.0)],
            dc_to_ac_efficiency: 1.0,
            ac_to_dc_efficiency: 1.0,
            standby_power_w: 0.0,
        };
        Ok(strs(&check_inverter_adjustment(
            &settings(call),
            &parameters,
        )))
    })
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

#[test]
fn load_inverter_profile() -> Result<(), Error> {
    replay("devsettings/inverter/load_inverter_profile", |call| {
        let profile = device(call).load_inverter_profile()?;
        Ok(method_value(
            Golden::Str(profile.inverter_model.clone()),
            &[],
            &[],
        ))
    })
}

#[test]
fn resolve_operating_parameters() -> Result<(), Error> {
    replay(
        "devsettings/inverter/resolve_operating_parameters",
        |call| {
            let p = device(call).resolve_operating_parameters(point_at(call, "point"))?;
            Ok(method_value(parameters_value(&p), &[], &[]))
        },
    )
}

#[test]
fn resolve_operating_parameters_or_defaults() -> Result<(), Error> {
    replay(
        "devsettings/inverter/resolve_operating_parameters_or_defaults",
        |call| {
            let store = call.arg("store").and_then(Golden::as_str).expect("a store");
            let (mut warnings, mut errors) = (Vec::new(), Vec::new());
            let p = device_in(call, store).resolve_operating_parameters_or_defaults(
                point_at(call, "point"),
                bool_arg(call, "report"),
                &mut warnings,
                &mut errors,
            )?;
            Ok(method_value(parameters_value(&p), &warnings, &errors))
        },
    )
}

#[test]
fn check_profile() -> Result<(), Error> {
    replay("devsettings/inverter/check_profile", |call| {
        let (errors, warnings) = device(call).check_profile()?;
        Ok(method_value(
            Golden::List(vec![strs(&errors), strs(&warnings)]),
            &[],
            &[],
        ))
    })
}

#[test]
fn uses_profile() -> Result<(), Error> {
    replay("devsettings/inverter/uses_profile", |call| {
        let text = |key: &str| call.arg(key).and_then(Golden::as_str).expect("a str");
        Ok(Golden::Bool(
            device(call).uses_profile(text("kind"), text("name")),
        ))
    })
}

#[test]
fn to_inverter_params() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/inverter/to_inverter_params")?.calls {
        if call.label == "negative battery index" {
            call.skip(
                "eos-models InverterParams holds battery_index as Option<usize>; Python keeps \
                 a negative index, see rust/PORTING.md",
            );
            continue;
        }
        report.add(call.compare_outcome(to_inverter_params_call(call)));
    }
    report.finish();
    Ok(())
}

fn to_inverter_params_call(call: &Call) -> Result<Golden, InverterError> {
    let device = device(call);
    let snapshot = match point_at(call, "snapshot") {
        Some(point) => Some(device.resolve_operating_parameters(Some(point))?),
        None => None,
    };
    let battery_index = call.arg("battery_index").expect("an index");
    let battery_index = (!battery_index.is_null())
        .then(|| usize::try_from(battery_index.as_i64().expect("an int")).expect("an index"));
    let params = device.to_inverter_params(snapshot.as_ref(), battery_index)?;
    Ok(method_value(inverter_params_value(&params), &[], &[]))
}

// ---------------------------------------------------------------------------
// Measurements
// ---------------------------------------------------------------------------

#[test]
fn measure_operating_point() -> Result<(), Error> {
    replay("devsettings/inverter/measure_operating_point", |call| {
        let mut warnings = Vec::new();
        let p = device(call).measure_operating_point(&StubMeasurement(values(call)), &mut warnings);
        let result = Golden::map([("temperature_degC", Golden::Float(p.temperature_degc))]);
        Ok(method_value(result, &warnings, &[]))
    })
}

#[test]
fn resolve_current_operating_parameters() -> Result<(), Error> {
    replay(
        "devsettings/inverter/resolve_current_operating_parameters",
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
        "devsettings/inverter/resolve_current_operating_parameters_or_defaults",
        |call| {
            let (mut warnings, mut errors) = (Vec::new(), Vec::new());
            let p = device(call).resolve_current_operating_parameters_or_defaults(
                &StubMeasurement(values(call)),
                bool_arg(call, "report"),
                &mut warnings,
                &mut errors,
            )?;
            Ok(method_value(parameters_value(&p), &warnings, &errors))
        },
    )
}

/// `InverterCommonSettings` is one class per store: an instance validated through one call
/// of the constructor validates through a second call with the same store; a distinct
/// store gets its own class.
#[test]
fn constructor_class_per_store() {
    let first = inverter_common_settings(store_named("main"));
    let second = inverter_common_settings(store_named("main"));
    let mut data = eos_pydantic::value::Dict::new();
    data.insert(Value::from("device_id"), Value::from("m"));
    let instance = model_validate(&first, &Value::Dict(data), None).expect("valid settings");
    let again = model_validate(&second, &instance, None).expect("the instance validates");
    assert!(matches!(again, Value::Model(_)));
    assert!(Arc::ptr_eq(&first, &second), "one class per store");
    let other = inverter_common_settings(Arc::new(StubStore {
        profiles: HashMap::new(),
        curves: PrecomputedCurveFactory,
    }));
    assert!(!Arc::ptr_eq(&first, &other), "distinct stores stay apart");
}

/// A derating curve whose lookup raises a subclass of `ValueError`: the resolution and
/// `check_profile` raise it, the effective parameters and the computed fields take the
/// inverter for unresolvable.
#[test]
fn lookup_failure() -> Result<(), Error> {
    replay("devsettings/inverter/lookup_failure", |call| {
        let store = call.arg("store").and_then(Golden::as_str).expect("a store");
        let class = inverter_common_settings(store_named(store));
        let data = plain(call.arg("document").expect("a document"));
        let instance = model_validate(&class, &data, None).expect("valid settings");
        let device = InverterDevice::new(model(&instance), store_named(store));
        let result = match call.arg("call").and_then(Golden::as_str).expect("a call") {
            "resolve_operating_parameters" => {
                parameters_value(&device.resolve_operating_parameters(None)?)
            }
            "check_profile" => {
                let (errors, warnings) = device.check_profile()?;
                Golden::List(vec![strs(&errors), strs(&warnings)])
            }
            "effective_parameters" => eos_devsettings::invertersettings::effective_parameters(
                model(&instance),
                &*store_named(store),
            )?
            .as_ref()
            .map_or(Golden::Null, parameters_value),
            "dump" => {
                let mut include = eos_pydantic::value::Dict::new();
                for name in [
                    "effective_nominal_power_w",
                    "effective_max_power_w",
                    "effective_dc_to_ac_efficiency",
                ] {
                    include.insert(Value::from(name), Value::Bool(true));
                }
                let options = eos_pydantic::serialize::DumpOptions {
                    include: Some(Value::Dict(include)),
                    ..eos_pydantic::serialize::DumpOptions::default()
                };
                let dumped = eos_pydantic::serialize::model_dump_json_mode(&instance, &options)
                    .map_err(|error| InverterError::Other {
                        class: error.class.to_owned(),
                        message: error.message,
                    })?;
                common::encode(&dumped)
            }
            other => panic!("no call {other}"),
        };
        Ok(method_value(result, &[], &[]))
    })
}
