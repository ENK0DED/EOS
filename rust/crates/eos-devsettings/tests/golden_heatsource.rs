//! Replays the golden cases of `parity/targets/devsettingsheatsource.py`: the heat source
//! settings and the heat pump models they nest.
//!
//! The preset catalog is rebuilt from the case `catalog`: its entries validated with
//! `HeatPumpProfile`, as `_read_catalog` of `devices/heatpump.py` does.

mod common;

use std::cell::RefCell;
use std::collections::HashMap;
use std::sync::{Arc, OnceLock};

use common::Registry;
use common::golden::plain;
use eos_devsettings::heatpump::{
    HEAT_PUMP_PRESET_IDS, HeatPumpPresets, heat_pump_capacity_point, heat_pump_cop_point,
    heat_pump_defrost_settings, heat_pump_electrical_settings, heat_pump_operating_point,
    heat_pump_profile, heat_pump_provenance, missing_preset, startup_modelled, water_heating_curve,
};
use eos_devsettings::heatsourcesettings::{
    HeatSourceError, WarningSink, heat_pump_configuration, heat_source_settings, measurement_keys,
    measurement_quantities, resolve_profile,
};
use eos_parity::{Call, Case, Error, Report, Value as Golden};
use eos_pydantic::model::{model_construct, model_validate};
use eos_pydantic::schema::ModelClass;
use eos_pydantic::value::{PyErrorValue, Value};

thread_local! {
    /// The warnings the validation on this thread logged.
    static WARNINGS: RefCell<Vec<String>> = const { RefCell::new(Vec::new()) };
}

fn settings_class() -> &'static Arc<ModelClass> {
    static CLASS: OnceLock<Arc<ModelClass>> = OnceLock::new();
    CLASS.get_or_init(|| {
        heat_source_settings(Arc::new(|message| {
            WARNINGS.with(|warnings| warnings.borrow_mut().push(message));
        }))
    })
}

fn configuration_class() -> Arc<ModelClass> {
    heat_pump_configuration()
}

fn profile_class() -> Arc<ModelClass> {
    heat_pump_profile()
}

/// The classes of the public constructors: an instance of one validates as a field of
/// another.
fn registry() -> &'static Registry {
    static REGISTRY: OnceLock<Registry> = OnceLock::new();
    REGISTRY.get_or_init(|| {
        let mut registry = Registry::default();
        registry.add(&[
            &heat_pump_cop_point(),
            &heat_pump_capacity_point(),
            &heat_pump_operating_point(),
            &heat_pump_provenance(),
            &heat_pump_profile(),
            &heat_pump_defrost_settings(),
            &heat_pump_electrical_settings(),
            &water_heating_curve(),
            &heat_pump_configuration(),
            settings_class(),
        ]);
        registry
    })
}

#[test]
fn validate() -> Result<(), Error> {
    common::replay_validate("devsettings/heatsource/validate", registry())
}

#[test]
fn assign() -> Result<(), Error> {
    common::replay_assign("devsettings/heatsource/assign", registry())
}

#[test]
fn dump() -> Result<(), Error> {
    common::replay_dump("devsettings/heatsource/dump", registry())
}

#[test]
fn describe() -> Result<(), Error> {
    common::replay_describe("devsettings/heatsource/describe", registry())
}

#[test]
fn drop_retired_fields() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/heatsource/drop_retired_fields")?.calls {
        let data = common::decode(call.arg("data")?, registry());
        WARNINGS.with(|warnings| warnings.borrow_mut().clear());
        let result = model_validate(settings_class(), &data, None);
        let logs = WARNINGS.with(|warnings| warnings.borrow_mut().split_off(0));
        let outcome = common::validation_outcome(result, registry()).map(|outcome| {
            let logs = logs
                .into_iter()
                .map(|message| {
                    Golden::List(vec![Golden::Str("WARNING".into()), Golden::Str(message)])
                })
                .collect();
            Golden::map([("outcome", outcome), ("logs", Golden::List(logs))])
        });
        report.add(call.compare_outcome(outcome));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// The preset catalog
// ---------------------------------------------------------------------------

/// The catalog: the recorded entries, validated with `HeatPumpProfile` on each lookup.
struct Catalog(HashMap<String, Golden>);

impl HeatPumpPresets for Catalog {
    fn get_heat_pump_preset(&self, preset_id: &Value) -> Result<Value, PyErrorValue> {
        let entry = preset_id
            .as_str_like()
            .and_then(|preset_id| self.0.get(preset_id))
            .ok_or_else(|| missing_preset(preset_id))?;
        Ok(model_validate(&profile_class(), &plain(entry), None).expect("a valid entry"))
    }
}

fn catalog() -> &'static Catalog {
    static CATALOG: OnceLock<Catalog> = OnceLock::new();
    CATALOG.get_or_init(|| {
        let case = Case::load("devsettings/heatsource/catalog").expect("the catalog");
        let call = &case.calls[0];
        call.skip("the data of the stub catalog; the test catalog compares it");
        let entries = call.result().expect("entries").as_map().expect("a map");
        Catalog(
            entries
                .iter()
                .map(|(name, entry)| (name.clone(), entry.clone()))
                .collect(),
        )
    })
}

/// The catalog holds one entry per identifier of `HeatPumpPresetId`.
#[test]
fn catalog_entries() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("devsettings/heatsource/catalog")?.calls {
        let expected = call.result().expect("entries").as_map()?;
        assert_eq!(expected.len(), HEAT_PUMP_PRESET_IDS.len());
        let entries = expected.keys().map(|name| {
            assert!(HEAT_PUMP_PRESET_IDS.contains(&name.as_str()), "{name}");
            (name.clone(), catalog().0[name.as_str()].clone())
        });
        report.add(call.compare_result(Golden::map(entries.collect::<Vec<_>>())));
    }
    report.finish();
    Ok(())
}

// ---------------------------------------------------------------------------
// Methods
// ---------------------------------------------------------------------------

fn replay(
    name: &str,
    mut each: impl FnMut(&Call) -> Result<Golden, HeatSourceError>,
) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        report.add(call.compare_outcome(each(call)));
    }
    report.finish();
    Ok(())
}

fn document(call: &Call) -> Value {
    plain(call.arg("document").expect("a document"))
}

#[test]
fn resolve_profile_cases() -> Result<(), Error> {
    replay("devsettings/heatsource/resolve_profile", |call| {
        let data = common::decode(call.arg("document").expect("a document"), registry());
        let construct = call
            .arg("construct")
            .and_then(Golden::as_bool)
            .expect("a bool");
        let configuration = if construct {
            let Value::Dict(dict) = &data else {
                panic!("a dict")
            };
            let values = dict
                .iter()
                .map(|(key, value)| (key.str(), value.clone()))
                .collect();
            model_construct(&configuration_class(), values).expect("constructed")
        } else {
            model_validate(&configuration_class(), &data, None).expect("valid settings")
        };
        let Value::Model(configuration) = &configuration else {
            panic!("a model")
        };
        resolve_profile(configuration, catalog()).map(|profile| common::encode(&profile))
    })
}

#[test]
fn startup_modelled_cases() -> Result<(), Error> {
    let electrical = heat_pump_electrical_settings();
    replay("devsettings/heatsource/startup_modelled", |call| {
        let value = model_validate(&electrical, &document(call), None).expect("valid settings");
        let Value::Model(model) = &value else {
            panic!("a model")
        };
        Ok(Golden::Bool(startup_modelled(model)))
    })
}

#[test]
fn measurement_quantities_cases() -> Result<(), Error> {
    replay("devsettings/heatsource/measurement_quantities", |call| {
        let value =
            model_validate(settings_class(), &document(call), None).expect("valid settings");
        let Value::Model(source) = &value else {
            panic!("a model")
        };
        let text = |text: &str| Golden::Str(text.to_owned());
        let quantities = measurement_quantities(source)
            .iter()
            .map(|(key, quantity)| Golden::List(vec![text(key), text(quantity)]))
            .collect();
        let keys = measurement_keys(source).into_iter().map(Golden::Str);
        Ok(Golden::map([
            ("quantities", Golden::List(quantities)),
            ("keys", Golden::List(keys.collect())),
        ]))
    })
}

/// `HeatSourceSettings` is one class per warning sink: an instance validated through one
/// call of the constructor validates through a second call with the same sink; a distinct
/// sink gets its own class.
#[test]
fn constructor_class_per_sink() {
    let sink: WarningSink = Arc::new(|_| {});
    let first = heat_source_settings(Arc::clone(&sink));
    let second = heat_source_settings(Arc::clone(&sink));
    let mut data = eos_pydantic::value::Dict::new();
    data.insert(Value::from("device_id"), Value::from("m"));
    data.insert(Value::from("max_electric_power_w"), Value::Float(2000.0));
    data.insert(
        Value::from("zone_ids"),
        Value::List(vec![Value::from("living")]),
    );
    let instance = model_validate(&first, &Value::Dict(data), None).expect("valid settings");
    let again = model_validate(&second, &instance, None).expect("the instance validates");
    assert!(matches!(again, Value::Model(_)));
    assert!(Arc::ptr_eq(&first, &second), "one class per sink");
    let other = heat_source_settings(Arc::new(|_| {}));
    assert!(!Arc::ptr_eq(&first, &other), "distinct sinks stay apart");
}
