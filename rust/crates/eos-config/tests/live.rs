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
fn heat_distribution_keeps_its_kind_over_a_restart() {
    let world = World::new("distribution");
    let bounds = r#"{"min_temperature_c": 5.0, "max_temperature_c": 60.0}"#;
    let air = format!(
        r#"{{"kind": "air", "air_capacity_j_per_k": 100000.0, "air_temperature_bounds": {bounds},
        "fan_levels": [{{"level_id": "low", "conductance_w_per_k": 100.0}}],
        "default_fan_level_id": "low"}}"#
    );
    let water = format!(
        r#"{{"kind": "water", "emitter_type": "radiator", "water_capacity_j_per_k": 100000.0,
        "emitter_capacity_j_per_k": 200000.0, "water_to_emitter_conductance_w_per_k": 200.0,
        "emitter_to_room_conductance_w_per_k": 150.0, "water_temperature_bounds": {bounds},
        "emitter_temperature_bounds": {bounds}}}"#
    );
    for (kind, distribution) in [
        ("air", air.as_str()),
        ("water", water.as_str()),
        ("direct", r#"{"kind": "direct"}"#),
    ] {
        let zones = loads(&format!(
            r#"{{"living": {{"enabled": false, "distribution": {distribution}}}}}"#
        ))
        .unwrap();
        let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
        config.set_nested_value("thermal/zones", &zones).unwrap();
        config.autosave().unwrap();
        let file = config.config_file_on_disk().unwrap();
        // Earlier versions wrote the file without the kind.
        let text = std::fs::read_to_string(&file).unwrap();
        let older = text
            .split_once(&format!("\"kind\": \"{kind}\""))
            .map(|(before, after)| {
                let before = before.trim_end().trim_end_matches(',');
                format!("{before}{after}")
            });
        assert!(older.is_some(), "{text}");
        for text in [Some(text.clone()), older].into_iter().flatten() {
            std::fs::write(&file, text).unwrap();
            let again = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
            let read = again
                .get_nested_value("thermal/zones/living/distribution/kind")
                .unwrap();
            assert_eq!(read.repr(), format!("'{kind}'"));
        }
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
    config
        .scoped(|| sections.battery_profiles.get("generic-lfp"))
        .unwrap();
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
    // The server starts with its defaults, reports the setting and keeps the file.
    let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
    assert!(
        config
            .load_error()
            .unwrap()
            .contains("devices.batteries.b.capacity_estimate.end: ")
    );
    config.autosave().unwrap();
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

/// A configuration with the fixed clock.
fn at_fixed_time(world: &World) -> ConfigEos {
    let runtime = eos_commonsettings::runtime::Runtime::system();
    let inputs = inputs(world);
    let sections = eos_config::classes::Sections::live(&inputs);
    let clock = Arc::new(support::FixedClock {
        temporary: format!("{}/temporary", world.text),
    });
    ConfigEos::new(inputs, sections, clock, runtime, &Dict::new()).unwrap()
}

/// What `run` returns, and its warnings and errors that hold a text.
fn logged<R>(text: &str, run: impl FnOnce() -> R) -> (R, usize) {
    let (result, records) = eos_log::capture(eos_log::Level::Warning, run);
    let count = records.iter().filter(|r| r.message.contains(text)).count();
    (result, count)
}

/// The names, modes and contents of the files in the folder, sorted.
fn files(world: &World) -> Vec<(String, u32, String)> {
    use std::os::unix::fs::PermissionsExt;
    let mut files: Vec<_> = std::fs::read_dir(&world.root)
        .unwrap()
        .flatten()
        .filter(|entry| entry.metadata().unwrap().is_file())
        .map(|entry| {
            (
                entry.file_name().into_string().unwrap(),
                entry.metadata().unwrap().permissions().mode() & 0o777,
                std::fs::read_to_string(entry.path()).unwrap(),
            )
        })
        .collect();
    files.sort();
    files
}

#[test]
fn new_configuration_files_are_private_and_copies_never_replace_each_other() {
    use std::os::unix::fs::PermissionsExt;
    let world = World::new("private");
    let path = world.root.join("EOS.config.json");
    let modes = |world: &World| -> Vec<(String, u32)> {
        let files = files(world).into_iter();
        files.map(|(name, mode, _)| (name, mode)).collect()
    };
    let mut config = at_fixed_time(&world);
    assert_eq!(modes(&world), [("EOS.config.json".into(), 0o600)]);
    std::fs::remove_file(&path).unwrap();
    config.to_config_file().unwrap();
    assert_eq!(modes(&world), [("EOS.config.json".into(), 0o600)]);

    // Two broken files within one second: a copy of each, both private.
    std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o644)).unwrap();
    let ((), reported) = logged("Kept a copy of the configuration file", || {
        for broken in ["{ first", "{ second"] {
            std::fs::write(&path, broken).unwrap();
            config.to_config_file().unwrap();
        }
    });
    let copies: Vec<_> = files(&world)
        .into_iter()
        .filter(|(name, ..)| name.contains(".unreadable."))
        .collect();
    let name = format!("EOS.config.unreadable.{}", support::STAMP);
    assert_eq!(
        copies,
        [
            (name.clone(), 0o600, "{ first".into()),
            (format!("{name}-2"), 0o600, "{ second".into()),
        ]
    );
    assert_eq!(reported, 2);
    // An existing file keeps its mode.
    assert_eq!(modes(&world)[0], ("EOS.config.json".into(), 0o644));

    // The same for the backups of two migrations.
    for latitude in [10.5, 20.5] {
        let old = format!(r#"{{"general":{{"version":"0.2.0","latitude":{latitude}}}}}"#);
        std::fs::write(&path, old).unwrap();
        config.reset_settings().unwrap();
    }
    let stamp = support::STAMP;
    let mut backups: Vec<String> = config
        .list_backups()
        .unwrap()
        .iter()
        .map(|(id, _)| id.str())
        .collect();
    backups.sort();
    backups.retain(|id| id.starts_with(stamp));
    assert_eq!(backups, [stamp.to_owned(), format!("{stamp}-2")]);
    assert!(
        modes(&world)
            .iter()
            .all(|(name, mode)| { name == "EOS.config.json" && *mode == 0o644 || *mode == 0o600 })
    );
    config.revert_settings(&format!("{stamp}-2")).unwrap();
    let latitude = config.get_nested_value("general/latitude").unwrap();
    assert_eq!(latitude.repr(), "20.5");
    config.revert_settings(stamp).unwrap();
    let latitude = config.get_nested_value("general/latitude").unwrap();
    assert_eq!(latitude.repr(), "10.5");
}

#[test]
fn only_a_regular_file_is_opened_as_configuration() {
    use std::os::unix::fs::{FileTypeExt, symlink};
    // Runs in a thread: a pipe without another end would block for ever.
    fn in_time(name: &str, run: impl FnOnce() + Send + 'static) {
        let (done, wait) = std::sync::mpsc::channel();
        let thread = std::thread::spawn(move || {
            run();
            let _ = done.send(());
        });
        match wait.recv_timeout(std::time::Duration::from_secs(20)) {
            Err(std::sync::mpsc::RecvTimeoutError::Timeout) => panic!("{name} blocks"),
            _ => thread.join().unwrap(),
        }
    }
    for (kind, message) in [
        ("pipe", "Expected a regular configuration file"),
        ("device", "Expected a regular configuration file"),
        ("folder", "Is a directory"),
    ] {
        in_time(kind, move || {
            let world = World::new("special");
            let path = world.root.join("EOS.config.json");
            let place = || match kind {
                "pipe" => assert!(
                    std::process::Command::new("mkfifo")
                        .arg(&path)
                        .status()
                        .unwrap()
                        .success()
                ),
                "device" => symlink("/dev/zero", &path).unwrap(),
                _ => std::fs::create_dir(&path).unwrap(),
            };
            let kept = || {
                let found = path.metadata().unwrap().file_type();
                found.is_fifo() || found.is_char_device() || found.is_dir()
            };
            let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
            std::fs::remove_file(&path).unwrap();
            place();
            config
                .set_nested_value("general/latitude", &Value::from(48.5))
                .unwrap();
            for error in [
                config.autosave().unwrap_err(),
                config.to_config_file().unwrap_err(),
                config.reset_settings().unwrap_err(),
            ] {
                assert!(error.to_string().contains(message), "{kind}: {error}");
            }
            assert!(kept(), "{kind}");
            // The start with such a file.
            let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
            assert!(config.load_error().unwrap().contains(message), "{kind}");
            config.autosave().unwrap();
            assert!(config.to_config_file().is_err());
            assert!(kept(), "{kind}");
        });
    }
}

#[test]
fn revert_restores_the_defaults_of_the_settings_wattwerk_adds() {
    let world = World::new("revert-native");
    let path = world.root.join("EOS.config.json");
    let version = support::VERSION;
    let backup = format!(r#"{{"general":{{"version":"{version}"}}}}"#);
    std::fs::write(world.root.join("EOS.config.old"), backup).unwrap();
    let current = r##"{"general":{"version":"VERSION"},
        "prediction":{"price_lookback_days":90,"keep_price_history":true,
            "weather_fallback_providers":["BrightSky"],"weather_max_age_hours":3},
        "eosdash":{"home":{"shape":"castle","cars":[{"vehicle_id":"ev1","paint":"#AB34EF"}]}}}"##
        .replace("VERSION", version);
    let shown = |config: &ConfigEos| -> Vec<String> {
        [
            "prediction/price_lookback_days",
            "prediction/keep_price_history",
            "prediction/weather_fallback_providers",
            "prediction/weather_max_age_hours",
            "eosdash/home",
        ]
        .map(|path| config.get_nested_value(path).unwrap().repr())
        .to_vec()
    };
    let defaults = ["35", "False", "[]", "0", "None"];
    // Set in the file, then the same at runtime.
    for at_runtime in [false, true] {
        std::fs::write(&path, &current).unwrap();
        let mut config = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
        if at_runtime {
            config
                .set_nested_value("prediction/price_lookback_days", &Value::from(120_i64))
                .unwrap();
        }
        assert_ne!(shown(&config)[..4], defaults[..4]);
        config.revert_settings("old").unwrap();
        assert_eq!(shown(&config), defaults);
        config.to_config_file().unwrap();
        let reloaded = ConfigEos::live(inputs(&world), &Dict::new()).unwrap();
        assert_eq!(shown(&reloaded), defaults);
    }
}

#[test]
fn warnings_of_the_migration_reach_the_log_without_values() {
    let world = World::new("migration-log");
    let old = r#"{"general":{"version":"0.2.0","latitude":"north-private"},
        "devices":{"batteries":{"old":{"device_id":"b1","capacity_wh":8000}},
            "inverters":[{"device_id":"inv1","max_power_w":5000}]},
        "server":{"port":"port-private"},
        "adapter":{"homeassistant":{"device_measurement_entity_ids":{
            "old-soc-factor":"sensor.soc"},
            "config_entity_ids":{"devices/inverters/7/max_power_w":"sensor.power"}}}}"#;
    std::fs::write(world.root.join("EOS.config.json"), old).unwrap();
    let (config, records) = eos_log::capture(eos_log::Level::Warning, || at_fixed_time(&world));
    assert_eq!(config.load_error(), None);
    for text in [
        "devices/batteries: the entry 'old' has the device_id 'b1'",
        "adapter/homeassistant/device_measurement_entity_ids: ['old-soc-factor'] start with",
        "there is no device at list position 7",
        "The value of 'server/port' in the configuration file is not valid any more",
        "The value of 'general/latitude' in the configuration file is not valid any more",
    ] {
        assert!(
            records.iter().any(|r| r.message.contains(text)),
            "{text}: {records:?}"
        );
    }
    assert!(!records.iter().any(|r| r.message.contains("-private")));
}
