//! Exercise the public server constructor and the REST and Python assignment APIs.

mod support;

use std::sync::Arc;

use eos_config::config::{ConfigEos, Host, Inputs, SystemHost};
use eos_config::error::{Error, class_of};
use eos_coremodel::pyjson::loads;
use eos_pydantic::errors::LocItem;
use eos_pydantic::value::{Dict, Value};
use support::World;

fn inputs(world: &World) -> Inputs {
    world.inputs(
        vec![
            ("EOS_DIR".into(), world.text.clone()),
            ("EOS_CONFIG_DIR".into(), world.text.clone()),
        ],
        Dict::new(),
    )
}

#[test]
fn weather_failover_is_opt_in_ordered_and_bounded() {
    let world = World::new("weather-fallback");
    let mut c = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let providers = "prediction/weather_fallback_providers";
    let age = "prediction/weather_max_age_hours";
    assert_eq!(c.get_nested_value(providers).unwrap().repr(), "[]");
    assert_eq!(c.get_nested_value(age).unwrap().repr(), "0");
    let order = loads(r#"["BrightSky","ClearOutside"]"#).unwrap();
    c.set_nested_value(providers, &order).unwrap();
    for bad in [
        r#"["BrightSky","BrightSky"]"#,
        r#"["WeatherImport"]"#,
        r#"["Unknown"]"#,
    ] {
        assert!(c.set_nested_value(providers, &loads(bad).unwrap()).is_err());
    }
    c.set_nested_value(age, &Value::from(3_i64)).unwrap();
    for bad in [-1_i64, 25] {
        assert!(c.set_nested_value(age, &Value::from(bad)).is_err());
    }
    c.autosave().unwrap();
    let reloaded = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    assert_eq!(
        reloaded.get_nested_value(providers).unwrap().repr(),
        order.repr()
    );
    assert_eq!(reloaded.get_nested_value(age).unwrap().repr(), "3");
}

/// tests/test_measurement.py, class TestMeasurementSensorChannels.
#[test]
fn sensors_of_zones_and_heat_sources_are_measurement_channels() {
    use eos_measurement::energy::{Quantity, Unit};
    let world = World::new("sensors");
    let settings = r#"{
        "devices": {"heat_sources": {"pump": {
            "kind": "heat_pump", "max_electric_power_w": 3000, "zone_ids": ["living"],
            "electric_power_measurement_key": "pump_power_w",
            "thermal_power_measurement_key": "pump_heat_w",
            "heat_pump": {
                "preset": "wolf_cha07",
                "delivery_temperature_measurement_key": "pump_delivery_c",
                "source_temperature_measurement_key": "pump_source_c"
            }
        }}},
        "thermal": {"zones": {"living": {
            "enabled": false,
            "room_temperature_measurement_key": "room_c",
            "presence_measurement_key": "presence",
            "target_measurement_key": "room_c",
            "distribution": {
                "kind": "air", "air_capacity_j_per_k": 100000.0,
                "air_temperature_bounds": {"min_temperature_c": 5.0, "max_temperature_c": 60.0},
                "fan_levels": [{"level_id": "low", "conductance_w_per_k": 100.0}],
                "default_fan_level_id": "low"
            },
            "distribution_measurements": {"air_temperature_measurement_key": "air_c"}
        }}},
        "measurement": {"channels": {"pump_heat_w": {
            "quantity": "power", "unit": "kW", "integration_method": "linear",
            "max_gap_seconds": 120
        }}}
    }"#;
    let Value::Dict(settings) = loads(settings).unwrap() else {
        panic!("settings");
    };
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let common = eos_data::sequence::SequenceSettings::default();
    let mut measurement = eos_config::measurement::create(&config, common.clone()).unwrap();
    assert!(measurement.measurement_channel("room_c").is_err());
    config.merge_settings_from_dict(&settings).unwrap();
    eos_config::measurement::refresh(&config, &mut measurement, common).unwrap();
    for (key, quantity, unit, gap) in [
        ("room_c", Quantity::Temperature, Unit::DegC, None),
        ("presence", Quantity::Presence, Unit::One, None),
        ("air_c", Quantity::Temperature, Unit::DegC, None),
        ("pump_power_w", Quantity::Power, Unit::W, Some(600_i64)),
        ("pump_heat_w", Quantity::Power, Unit::KW, Some(120)),
        ("pump_delivery_c", Quantity::Temperature, Unit::DegC, None),
        ("pump_source_c", Quantity::Temperature, Unit::DegC, None),
    ] {
        let channel = measurement.measurement_channel(key).unwrap();
        assert_eq!((channel.quantity, channel.unit), (quantity, unit), "{key}");
        assert_eq!(
            channel
                .max_gap_seconds
                .as_ref()
                .and_then(|gap| gap.as_i64()),
            gap,
            "{key}"
        );
        let keys = measurement.sequence.record_keys();
        assert_eq!(keys.iter().filter(|k| *k == key).count(), 1, "{key}");
    }
}

#[test]
fn price_history_options_survive_restart_and_can_be_reset() {
    let world = World::new("price-history");
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    for (days, keep) in [(365_i64, true), (35, false)] {
        config
            .set_nested_value("prediction/price_lookback_days", &Value::from(days))
            .unwrap();
        config
            .set_nested_value("prediction/keep_price_history", &Value::Bool(keep))
            .unwrap();
        config.autosave().unwrap();
        config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
        assert_eq!(
            config
                .get_nested_value("prediction/price_lookback_days")
                .unwrap()
                .repr(),
            days.to_string()
        );
        assert!(
            matches!(config.get_nested_value("prediction/keep_price_history"), Ok(Value::Bool(b)) if b == keep)
        );
    }
}

#[test]
fn live_settings_survive_a_restart_without_saving_environment_overrides() {
    let world = World::new("live");
    let mut startup = inputs(&world);
    startup
        .environ
        .push(("EOS_CACHE__CLEANUP_INTERVAL".into(), "45".into()));
    let mut config = ConfigEos::live(startup, &Dict::new()).unwrap();
    let sections = config.sections();
    assert!(Arc::ptr_eq(
        &sections.cache,
        &eos_cache::cachesettings::cache_common_settings()
    ));
    assert!(Arc::ptr_eq(
        &sections.database,
        eos_database::settings::database_common_settings()
    ));
    assert!(Arc::ptr_eq(
        &sections.thermal,
        eos_thermal::thermalsettings::thermal_common_settings()
    ));
    assert!(
        config
            .scoped(|| sections.battery_profiles.get("generic-lfp"))
            .is_ok()
    );
    assert_eq!(
        config
            .get_nested_value("cache/cleanup_interval")
            .unwrap()
            .repr(),
        "45.0"
    );
    let fee = "elecfee/elecfeefixed/consumption_amt_kwh/windows";
    let windows = loads(r#"[{"start_time":"10:00","end_time":"11:00","value":0.1}]"#).unwrap();
    config.set_nested_value_detailed(fee, &windows).unwrap();
    config
        .set_nested_value(&format!("{fee}/0/value"), &Value::Float(0.25))
        .unwrap();
    config.autosave().unwrap();

    let reloaded = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    assert!(reloaded.load_error().is_none());
    assert_eq!(
        reloaded
            .get_nested_value(&format!("{fee}/0/value"))
            .unwrap()
            .repr(),
        "0.25"
    );
    assert_eq!(
        reloaded
            .get_nested_value("cache/cleanup_interval")
            .unwrap()
            .repr(),
        "300.0"
    );
    assert_eq!(
        std::fs::read_to_string(world.root.join("EOS.config.json")).unwrap(),
        config.to_config_json().unwrap()
    );
    assert!(reloaded.to_json_data().is_ok());
    let stamp = SystemHost.timestamp();
    assert!(stamp.len() == 14 && stamp.bytes().all(|b| b.is_ascii_digit()));
}

#[test]
fn detailed_errors_keep_the_cause_and_both_setters_roll_back() {
    let world = World::new("cause");
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let generation = config.settings_generation();
    let original = config.to_config_json().unwrap();
    let invalid = loads(r#"[{"end":"2026-03-20"}]"#).unwrap();
    let path = "presence/absences";
    let legacy = config.set_nested_value(path, &invalid).unwrap_err();
    assert_eq!(class_of(&legacy), "ValueError");
    assert!(legacy.to_string().contains("Error updating model"));
    let error = config
        .set_nested_value_detailed(path, &invalid)
        .unwrap_err();
    let Error::Validation(validation) = error else {
        panic!("{error}")
    };
    assert_eq!(validation.errors.len(), 1);
    let line = &validation.errors[0];
    assert_eq!(line.kind.type_name, "missing");
    assert_eq!(
        line.loc,
        [
            LocItem::Str("absences".into()),
            LocItem::Int(0),
            LocItem::Str("start".into())
        ]
    );
    // Python invalidates settings caches in a finally block after each attempt.
    assert_eq!(config.settings_generation(), generation + 2);
    assert_eq!(config.to_config_json().unwrap(), original);
}

#[test]
fn invalid_nested_models_and_references_cannot_be_saved() {
    let world = World::new("invalid");
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let original = config.to_config_json().unwrap();
    for (json, field) in [
        (r#"{"database":{"provider":"absent"}}"#, "provider"),
        (r#"{"cache":{"cleanup_interval":1}}"#, "cleanup_interval"),
        (
            r#"{"thermal":{"zones":{"desk":{"zone_id":"desk","presence_area_id":"unknown"}}}}"#,
            "unknown presence area",
        ),
        (
            r#"{"devices":{"batteries":{"b":{"capacity_estimate":{"start":"2026-02-01","unknown":true}}}}}"#,
            "capacity_estimate",
        ),
        (
            r#"{"presence":{"zones":{"desk":{"measurement_key":"pir","ignore_windows":[["01:00+02:00","03:00"]]}}}}"#,
            "ignore_windows",
        ),
        (
            r#"{"presence":{"absences":[{"start":"2026-02-01T10:00Z","end":"2026-02-01T12:00"}]}}"#,
            "both carry an offset",
        ),
        (
            r#"{"elecfee":{"elecfeefixed":{"feedin_amt_kwh":{"windows":[{"value":0.1,"duration":"1 hour"}]}}}}"#,
            "start_time",
        ),
    ] {
        let Value::Dict(update) = loads(json).unwrap() else {
            unreachable!()
        };
        let error = config.merge_settings_from_dict(&update).expect_err(json);
        assert!(error.to_string().contains(field), "{json} {error}");
        assert_eq!(config.to_config_json().unwrap(), original, "{json}");
    }
}

#[test]
fn profile_store_tracks_the_live_data_folder() {
    let world = World::new("profiles");
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let data = world.root.join("alternate");
    let profiles = data.join("profile/battery");
    std::fs::create_dir_all(&profiles).unwrap();
    std::fs::copy(
        std::path::Path::new(&support::package_root())
            .join("data/profile/battery/generic-lfp.json"),
        profiles.join("custom.json"),
    )
    .unwrap();
    let custom =
        |config: &ConfigEos| config.scoped(|| config.sections().battery_profiles.get("custom"));
    assert!(custom(&config).is_err());
    config
        .set_nested_value(
            "general/data_folder_path",
            &Value::from(data.to_str().unwrap()),
        )
        .unwrap();
    assert!(custom(&config).is_ok());
    config.reset_settings().unwrap();
    assert!(custom(&config).is_err());
}

#[test]
fn invalid_current_file_is_rejected_without_overwriting_it() {
    let world = World::new("invalid-file");
    let path = world.root.join("EOS.config.json");
    let input = r#"{"general":{"version":"VERSION"},"devices":{"batteries":{"b":{"capacity_estimate":{"end":"2026-03-20"}}}}}"#.replace("VERSION", support::VERSION);
    std::fs::write(&path, &input).unwrap();
    let Err(Error::Validation(validation)) = ConfigEos::live(inputs(&world), &Dict::new()) else {
        panic!("Expected invalid capacity estimate to stop startup")
    };
    assert!(
        validation
            .errors
            .iter()
            .any(|error| error.kind.type_name == "timezone_aware"
                && error.loc.ends_with(&[
                    LocItem::Str("capacity_estimate".into()),
                    LocItem::Str("end".into())
                ]))
    );
    assert_eq!(std::fs::read_to_string(path).unwrap(), input);
}

#[test]
fn device_provider_and_time_window_classes_share_the_settings_base() {
    let world = World::new("base");
    let config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let base = eos_commonsettings::configabc::settings_base_model();
    assert!(config.classes().battery.inherits(base));
    assert!(config.classes().section("presence").unwrap().inherits(base));
    let Value::Model(schedule) = config
        .get_nested_value("elecfee/elecfeefixed/consumption_amt_kwh")
        .unwrap()
    else {
        panic!("Expected a fee schedule")
    };
    assert!(schedule.class.inherits(base));
}

#[test]
fn shared_house_appearance_is_optional_validated_and_persistent() {
    let world = World::new("house");
    let mut c = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    let path = "eosdash/home";
    assert!(matches!(c.get_nested_value(path).unwrap(), Value::None));
    // Older clients could save the same vehicle in both spaces. As in the
    // dashboard, keep the first appearance and leave the other space free.
    let duplicate = loads(
        r#"{"cars":[{"vehicle_id":"ev1","body":"sedan"},{"vehicle_id":"ev1","body":"suv"}]}"#,
    )
    .unwrap();
    c.set_nested_value(path, &duplicate).unwrap();
    let Value::List(cars) = c.get_nested_value("eosdash/home/cars").unwrap() else {
        panic!("Expected a list of parked vehicles");
    };
    assert_eq!(cars.len(), 1);
    assert!(cars[0].repr().contains("sedan"));
    let distinct = loads(r#"[{"vehicle_id":"ev1"},{"vehicle_id":"ev2"}]"#).unwrap();
    c.set_nested_value("eosdash/home/cars", &distinct).unwrap();
    assert!(
        matches!(c.get_nested_value("eosdash/home/cars").unwrap(), Value::List(cars) if cars.len() == 2)
    );
    let home = loads(r##"{"shape":"castle","garage":false,"solar_layout":"both","facing":"NW","balcony_panels":4,"cars":[{"vehicle_id":"ev1","body":"estate","paint":"#AB34EF"}]}"##).unwrap();
    c.set_nested_value(path, &home).unwrap();
    for invalid in [
        r#"{"shape":"unknown"}"#,
        r#"{"balcony_panels":5}"#,
        r#"{"cars":[{"vehicle_id":"ev1","paint":"invalid"}]}"#,
        r#"{"cars":[{"vehicle_id":"a"},{"vehicle_id":"b"},{"vehicle_id":"c"}]}"#,
    ] {
        assert!(c.set_nested_value(path, &loads(invalid).unwrap()).is_err());
    }
    c.set_nested_value("eosdash/home/facing", &Value::from("NE"))
        .unwrap();
    c.autosave().unwrap();
    let reloaded = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    for (field, expected) in [
        ("shape", "castle"),
        ("facing", "NE"),
        ("solar_layout", "both"),
    ] {
        assert_eq!(
            reloaded
                .get_nested_value(&format!("{path}/{field}"))
                .unwrap()
                .as_str_like(),
            Some(expected)
        );
    }
    assert!(
        reloaded
            .get_nested_value("eosdash/home/cars")
            .unwrap()
            .repr()
            .contains("#AB34EF")
    );
}
