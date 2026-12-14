//! Offline REST recordings and state transitions across real services.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use std::{
    collections::BTreeMap,
    fs,
    sync::{Arc, Mutex},
};

use eos_cache::coreabc::Registry;
use eos_commonsettings::runtime::{FixedEnvironment, Runtime};
use eos_config::{classes::Sections, config::ConfigEos};
use eos_coremodel::pyjson;
use eos_data::measurement::Measurement;
use eos_data::timestamp::{instant_us, parse_datetime};
use eos_ems::EnergyManagement;
use eos_http::{
    app::Reply, eosroutes::ROUTES, log::MemoryLog, problem, request::Request, response::Response,
    router::PathPattern,
};
use eos_prediction::{Inputs, Prediction};
use eos_presencerest::{Profiles, State, handle, open_fixture_store, register};
use eos_pydantic::value::{Dict, Value};
use eos_requests::Fixtures;
use eos_thermal::presencehistory::PresenceHistory;
use eos_thermal::quality::MeasurementSample;
use eos_time::{
    context::{Clock, Context, Environ, now_us, with_context},
    tzdb::TzSource,
};
use serde_json::Value as Json;
use support::World;

struct Worker {
    world: World,
    config: ConfigEos,
    profiles: Arc<Profiles>,
    history: Arc<Mutex<PresenceHistory>>,
}

impl Worker {
    fn new() -> Self {
        let world = World::new("presence");
        let inputs = world.inputs(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
        );
        let mut sections = Sections::live(&inputs);
        sections.providers.host_resolver = Arc::new(support::Localhost);
        let profiles = Profiles::install(&inputs, &mut sections);
        let mut runtime = Runtime::system();
        runtime.environment = Arc::new(FixedEnvironment(
            inputs
                .environ
                .iter()
                .map(|(k, v)| (k.clone(), v.into()))
                .collect(),
        ));
        let config = ConfigEos::new(
            inputs,
            sections,
            Arc::new(support::FixedClock {
                temporary: format!("{}/temporary", world.text),
            }),
            runtime,
            &Dict::new(),
        )
        .unwrap();
        Self {
            world,
            config,
            profiles,
            history: Arc::default(),
        }
    }

    fn state(&self) -> State<'_> {
        State {
            config: &self.config,
            profiles: &self.profiles,
            presence: Some(&self.history),
        }
    }

    fn profile_files(&self) -> BTreeMap<String, String> {
        let mut files = BTreeMap::new();
        for kind in ["battery", "inverter"] {
            let folder = self.world.root.join("profile").join(kind);
            if folder.exists() {
                for entry in fs::read_dir(folder).unwrap() {
                    let path = entry.unwrap().path();
                    files.insert(
                        path.strip_prefix(&self.world.root)
                            .unwrap()
                            .to_str()
                            .unwrap()
                            .into(),
                        fs::read_to_string(path).unwrap(),
                    );
                }
            }
        }
        files
    }
}

fn send(mut state: State<'_>, mut request: Request) -> Response {
    let (row, parameters) = ROUTES
        .iter()
        .filter(|row| row.0 == request.method)
        .find_map(|r| {
            PathPattern::compile(r.1)
                .unwrap()
                .matches(&request.path)
                .map(|p| (r, p))
        })
        .unwrap();
    request.path_params = parameters;
    match handle(row, request.clone(), &mut state) {
        Ok(Reply::Response(r)) => r,
        Ok(Reply::Content(_)) => panic!("missing response model"),
        Err(raised) => problem::handle(&raised, &request, &MemoryLog::default()),
    }
}

fn frozen(now: &str, run: impl FnOnce()) {
    let clock = Clock::Frozen(instant_us(&parse_datetime(now).unwrap()).unwrap());
    with_context(
        Context::new(TzSource::System, Environ::of_process(), clock),
        run,
    );
}

fn replay(source: &str) {
    let case: Json = serde_json::from_str(source).unwrap();
    frozen(case["setup"]["now"].as_str().unwrap(), || {
        let worker = Worker::new();
        open_fixture_store(&worker.config, &worker.history).unwrap();
        let mut files = BTreeMap::new();
        for step in case["exchanges"].as_array().unwrap() {
            let label = &step["label"];
            let req = &step["request"];
            let resp = &step["response"];
            let path = req["target"].as_str().unwrap();
            let request = Request {
                method: req["method"].as_str().unwrap().into(),
                path: eos_http::pyurl::unquote(path),
                raw_path: path.as_bytes().to_vec(),
                headers: req["headers"]
                    .as_array()
                    .unwrap()
                    .iter()
                    .map(|pair| {
                        (
                            pair[0].as_str().unwrap().to_ascii_lowercase().into_bytes(),
                            pair[1].as_str().unwrap().as_bytes().to_vec(),
                        )
                    })
                    .collect(),
                body: req["body"]["text"].as_str().unwrap().as_bytes().to_vec(),
                ..Default::default()
            };
            let actual = send(worker.state(), request);
            assert_eq!(
                Json::from(actual.status),
                resp["status"],
                "{label} {}",
                String::from_utf8_lossy(&actual.body)
            );
            let expected = resp["body"]["text"]
                .as_str()
                .unwrap()
                .replace("@EOS_PARITY_PACKAGE@", &support::package_root())
                .replace("@EOS_PARITY_ROOT@", &worker.world.text);
            let body = String::from_utf8(actual.body).unwrap();
            if body != expected {
                let pos = body
                    .bytes()
                    .zip(expected.bytes())
                    .position(|(a, b)| a != b)
                    .unwrap_or(body.len().min(expected.len()));
                let around = |s: &str| {
                    String::from_utf8_lossy(
                        &s.as_bytes()[pos.saturating_sub(80)..(pos + 200).min(s.len())],
                    )
                    .into_owned()
                };
                panic!(
                    "{label}, byte {pos}\n actual {}\n expected {}",
                    around(&body),
                    around(&expected)
                );
            }
            let headers = resp["headers"]
                .as_array()
                .unwrap()
                .iter()
                .map(|pair| {
                    let key = pair[0].as_str().unwrap();
                    let value = if key == "content-length" {
                        expected.len().to_string()
                    } else {
                        pair[1].as_str().unwrap().to_string()
                    };
                    (key.to_string(), value.into_bytes())
                })
                .collect::<Vec<_>>();
            assert_eq!(actual.headers, headers, "{label}");
            for (file, change) in step["files"].as_object().unwrap() {
                if change.is_null() {
                    files.remove(file);
                } else {
                    files.insert(file.clone(), change["text"].as_str().unwrap().to_string());
                }
            }
            assert_eq!(worker.profile_files(), files, "{label}");
        }
    });
}

#[test]
fn reported_absences() {
    replay(include_str!(
        "../../../../parity/rest/golden/a/presence.json"
    ));
}
#[test]
fn profile_documents() {
    replay(include_str!(
        "../../../../parity/rest/golden/a/profile.json"
    ));
}
#[test]
fn validation_and_missing_documents() {
    replay(include_str!(
        "../../../../parity/rest/golden/b/presence_profile.json"
    ));
}

const NOW: &str = "2026-09-16T08:20:30.123456Z";
const ABSENCES: &str = "/v1/thermal/absences";

fn call(state: State<'_>, method: &str, path: &str, body: &str, status: u16) -> Json {
    let result = send(
        state,
        Request {
            method: method.into(),
            path: path.into(),
            headers: vec![(b"content-type".to_vec(), b"application/json".to_vec())],
            body: body.as_bytes().to_vec(),
            ..Default::default()
        },
    );
    let content: Json = serde_json::from_slice(&result.body).unwrap();
    assert_eq!(result.status, status, "{method} {path}: {content}");
    content
}

impl Worker {
    fn merge(&mut self, data: &str) {
        let Value::Dict(settings) = pyjson::loads(data).unwrap() else {
            panic!("settings")
        };
        self.config.merge_settings_from_dict(&settings).unwrap();
    }

    fn measurement(&self) -> Measurement {
        Measurement::new(self.config.section("measurement").unwrap(), &[]).unwrap()
    }

    fn refresh(
        &self,
        prediction: &mut Prediction,
        measurement: &mut Measurement,
    ) -> eos_data::Result<()> {
        let transport = Fixtures::new(vec![]);
        let start = parse_datetime("2026-09-16T08:00:00Z")?;
        let result = prediction.update_provider(
            "PresenceHistory",
            &mut Inputs::new(
                &self.config,
                measurement,
                Some(&start),
                &Registry::new(),
                &transport,
            ),
            false,
            true,
        );
        assert!(transport.outgoing().is_empty());
        result
    }

    fn values(&self, prediction: &mut Prediction, key: &str) -> Vec<f64> {
        prediction
            .key_to_raw_series(&self.config, key, None, None, false)
            .unwrap()
            .values
            .as_floats()
    }
}

#[test]
fn report_sensor_and_return_reach_the_shared_ems_provider() {
    frozen(NOW, || {
        let mut w = Worker::new();
        let ems = EnergyManagement::default();
        w.history = ems.presence.clone();
        let mut prediction = Prediction::new(&w.config).unwrap();
        register(&mut prediction, ems.presence.clone()).unwrap();
        w.refresh(&mut prediction, &mut w.measurement()).unwrap();
        assert!(ems.presence.lock().unwrap().opened_store().is_none());
        let record = call(
            w.state(),
            "POST",
            ABSENCES,
            r#"{"start":"2026-09-16T09:00:00","zone_ids":["hall"]}"#,
            200,
        );
        assert_eq!(record["start"], "2026-09-16T09:00:00+02:00");
        assert_eq!(
            ems.presence
                .lock()
                .unwrap()
                .opened_store()
                .unwrap()
                .planning_absences()
                .unwrap()
                .len(),
            1
        );
        w.merge(r#"{
            "prediction":{"hours":1},
            "measurement":{"channels":{"motion":{"quantity":"presence","unit":"1"}}},
            "presence":{"provider":"PresenceHistory","zones":{"hall":{"measurement_key":"motion"},"bed":{"measurement_key":"motion"}}}
        }"#);
        let mut measurement = w.measurement();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        let provider = prediction.provider_by_id("PresenceHistory").unwrap();
        assert_eq!(
            instant_us(provider.update_datetime.as_ref().unwrap()).unwrap(),
            now_us()
        );
        assert_eq!(
            instant_us(
                ems.presence
                    .lock()
                    .unwrap()
                    .update_datetime
                    .as_ref()
                    .unwrap()
            )
            .unwrap(),
            now_us()
        );
        let probability = prediction
            .key_to_raw_series(&w.config, "presence_probability_hall", None, None, false)
            .unwrap();
        assert_eq!(
            probability.index[0],
            instant_us(&parse_datetime("2026-09-16T08:30:00Z").unwrap()).unwrap()
        );
        assert_eq!(probability.values.as_floats(), [0.; 4]);
        for key in [
            "presence_upper_hall",
            "presence_comfort_hall",
            "presence_support_days_hall",
        ] {
            assert_eq!(w.values(&mut prediction, key), [0.; 4]);
        }
        assert!(
            w.values(&mut prediction, "presence_baseline_hall")
                .iter()
                .all(|v| v.is_nan())
        );
        assert_eq!(w.values(&mut prediction, "presence_comfort_bed"), [1.; 4]);
        measurement
            .import_samples(&[MeasurementSample {
                key: "motion".into(),
                date_time: parse_datetime(NOW).unwrap(),
                value: Some(1.),
                quality: Default::default(),
            }])
            .unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall"),
            [1.; 4]
        );
        // A fresh measurement object must be used on each pass.
        w.refresh(&mut prediction, &mut w.measurement()).unwrap();
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall"),
            [0.; 4]
        );
        let back = call(w.state(), "POST", "/v1/thermal/absences/back", "", 200);
        assert_eq!(back["ended"][0]["id"], record["id"]);
        assert_eq!(back["ended"][0]["end"], "2026-09-16T10:20:30.123456+02:00");
        w.refresh(&mut prediction, &mut w.measurement()).unwrap();
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall"),
            [1.; 4]
        );
        assert_eq!(w.values(&mut prediction, "presence_comfort_hall"), [1.; 4]);
        w.merge(r#"{"presence":{"absence_return_hold_minutes":0}}"#);
        w.refresh(&mut prediction, &mut w.measurement()).unwrap();
        assert!(
            w.values(&mut prediction, "presence_probability_hall")
                .iter()
                .all(|v| v.is_nan())
        );
        w.history = Arc::default();
        let restarted = call(w.state(), "GET", ABSENCES, "", 200);
        assert!(restarted["active"].is_null());
        assert_eq!(restarted["absences"], back["ended"]);
    });
}

#[test]
fn absent_provider_validation_and_store_lifetime() {
    frozen(NOW, || {
        let mut w = Worker::new();
        let unavailable = || State {
            presence: None,
            ..w.state()
        };
        assert_eq!(
            call(unavailable(), "GET", ABSENCES, "", 503)["title"],
            "Presence provider unavailable"
        );
        call(unavailable(), "POST", ABSENCES, r#"{"unknown":true}"#, 422);
        let path = "/v1/thermal/absences/trip";
        let record = call(
            w.state(),
            "PUT",
            path,
            r#"{"start":"2026-10-25T02:55:00","end":"2026-10-25T01:05:00Z"}"#,
            200,
        );
        assert_eq!(record["start"], "2026-10-25T02:55:00+02:00");
        assert_eq!(record["end"], "2026-10-25T02:05:00+01:00");
        w.config
            .assign("general", "timezone_override", Value::from("UTC"))
            .unwrap();
        let other = w.world.root.join("other");
        fs::create_dir(&other).unwrap();
        w.config
            .assign(
                "general",
                "data_folder_path",
                Value::Str(other.to_string_lossy().into()),
            )
            .unwrap();
        let changed = call(w.state(), "PUT", path, r#"{"label":"new"}"#, 200);
        assert_eq!(changed["start"], "2026-09-16T10:20:30.123456+02:00");
        assert_eq!(
            call(w.state(), "GET", ABSENCES, "", 200)["absences"],
            serde_json::json!([changed])
        );
        assert_eq!(call(w.state(), "DELETE", path, "", 200), changed);
        assert_eq!(
            call(w.state(), "GET", ABSENCES, "", 200)["absences"],
            serde_json::json!([])
        );
        assert!(w.world.root.join("presence-absences.json").exists());
        assert!(!other.join("presence-absences.json").exists());
    });
}

#[test]
fn shared_device_cache_and_delete_guards_follow_settings() {
    let mut w = Worker::new();
    let capacity = |w: &Worker| {
        w.config.scoped(|| {
            w.config
                .sections()
                .battery_profiles
                .get("generic-lfp")
                .unwrap()
                .nominal_capacity_wh()
        })
    };
    let path = "/v1/profile/battery/generic-lfp";
    let mut document = call(w.state(), "GET", path, "", 200);
    assert_eq!(capacity(&w), None);
    document["nominal_capacity_wh"] = Json::from(5000.);
    call(w.state(), "PUT", path, &document.to_string(), 200);
    assert_eq!(capacity(&w), Some(5000.));
    w.merge(r#"{"devices":{"batteries":{"bat":{"device_id":"bat"}}}}"#);
    assert_eq!(
        call(w.state(), "DELETE", path, "", 200)["source"],
        "package"
    );
    assert_eq!(capacity(&w), None);
    let custom = "/v1/profile/battery/own";
    call(w.state(), "PUT", custom, &document.to_string(), 200);
    let inv = call(
        w.state(),
        "GET",
        "/v1/profile/inverter/generic-hybrid",
        "",
        200,
    );
    call(
        w.state(),
        "PUT",
        "/v1/profile/inverter/own",
        &inv.to_string(),
        200,
    );
    w.merge(r#"{"devices":{"batteries":{"bat":{"device_id":"bat","battery_profile":"own"}},"electric_vehicles":{"ev":{"device_id":"ev","battery_profile":"own"}},"inverters":{"inv":{"device_id":"inv","inverter_profile":"own"}}}}"#);
    let refusal = call(w.state(), "DELETE", custom, "", 409);
    assert_eq!(refusal["title"], "Profile in use");
    assert!(refusal["detail"].as_str().unwrap().contains("bat, ev"));
    assert!(
        call(w.state(), "DELETE", "/v1/profile/inverter/own", "", 409)["detail"]
            .as_str()
            .unwrap()
            .contains("used by inv ")
    );
    let other = w.world.root.join("new");
    fs::create_dir(&other).unwrap();
    w.config
        .assign(
            "general",
            "data_folder_path",
            Value::Str(other.to_string_lossy().into()),
        )
        .unwrap();
    call(w.state(), "GET", custom, "", 404);
    call(w.state(), "PUT", path, &document.to_string(), 200);
    assert!(other.join("profile/battery/generic-lfp.json").exists());
    assert_eq!(capacity(&w), Some(5000.));
}

#[test]
fn failed_write_or_bad_file_does_not_report_success() {
    let w = Worker::new();
    let path = "/v1/profile/inverter/generic-hybrid";
    let document = call(w.state(), "GET", path, "", 200);
    let folder = w.world.root.join("profile/inverter");
    fs::create_dir_all(&folder).unwrap();
    let file = folder.join("generic-hybrid.json");
    fs::write(&file, b"{").unwrap();
    assert_eq!(
        call(w.state(), "GET", path, "", 422)["title"],
        "Profile retrieval failed"
    );
    fs::remove_file(&file).unwrap();
    fs::create_dir(&file).unwrap();
    assert_eq!(
        call(w.state(), "PUT", path, &document.to_string(), 500)["title"],
        "Profile save failed"
    );
    assert_eq!(
        call(w.state(), "DELETE", path, "", 422)["title"],
        "Profile delete failed"
    );
    assert!(file.is_dir());
}

#[test]
fn live_bindings_keep_earlier_writes_if_a_later_measurement_is_missing() {
    frozen(NOW, || {
        let mut w = Worker::new();

        w.merge(r#"{"general":{"data_folder_path":"storage"},"prediction":{"hours":1},"measurement":{"channels":{"motion":{"quantity":"presence","unit":"1"}}},"presence":{"provider":"PresenceHistory","zones":{"hall":{"measurement_key":"motion"}}}}"#);
        let mut measurement = w.measurement();
        let mut prediction = Prediction::new(&w.config).unwrap();
        register(&mut prediction, w.history.clone()).unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        w.merge(r#"{"measurement":{"channels":{"office_motion":{"quantity":"presence","unit":"1"}}},"presence":{"zones":{"office":{"measurement_key":"office_motion"}},"absences":[{"start":"2026-09-16T08:00:00Z"}]}}"#);
        let err = w.refresh(&mut prediction, &mut measurement).unwrap_err();
        assert_eq!(err.class, "ValueError");
        assert!(err.message.contains("office_motion"));
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall"),
            [0.; 4]
        );
        let transport = Fixtures::new(vec![]);
        prediction
            .update_data(
                &mut Inputs::new(
                    &w.config,
                    &mut w.measurement(),
                    None,
                    &Registry::new(),
                    &transport,
                ),
                false,
                false,
            )
            .unwrap();
        assert!(transport.outgoing().is_empty());
        assert_eq!(
            w.values(&mut prediction, "presence_probability_office"),
            [0.; 4]
        );
        assert_eq!(w.values(&mut prediction, "presence_comfort_hall"), [0.; 4]);
        call(w.state(), "PUT", "/v1/thermal/absences/trip", "{}", 200);
        assert!(w.world.root.join("storage/presence-absences.json").exists());
    });
}

#[test]
fn damaged_store_recovers_and_replacement_respects_the_entry_limit() {
    frozen(NOW, || {
        let w = Worker::new();
        let file = w.world.root.join("presence-absences.json");
        fs::write(&file, b"{").unwrap();
        assert_eq!(
            call(w.state(), "GET", ABSENCES, "", 200)["absences"],
            serde_json::json!([])
        );
        assert_eq!(
            fs::read(w.world.root.join(format!(
                "presence-absences.json.damaged-{}",
                now_us() / 1_000_000
            )))
            .unwrap(),
            b"{"
        );
        let records = (0..64)
            .map(|i| serde_json::json!({"id":i.to_string(),"start":NOW}))
            .collect::<Vec<_>>();
        let data = serde_json::json!({"version":1,"absences":records}).to_string();
        fs::write(&file, &data).unwrap();
        assert_eq!(
            call(w.state(), "POST", ABSENCES, "{}", 422)["detail"],
            "At most 64 stored absences"
        );
        assert_eq!(fs::read_to_string(&file).unwrap(), data);
        call(
            w.state(),
            "PUT",
            "/v1/thermal/absences/0",
            r#"{"label":"replacement"}"#,
            200,
        );
        let listed = call(w.state(), "GET", ABSENCES, "", 200);
        let entries = listed["absences"].as_array().unwrap();
        assert_eq!(entries.len(), 64);
        assert!(
            entries
                .iter()
                .any(|entry| entry["id"] == "0" && entry["label"] == "replacement")
        );
    });
}

#[test]
fn presence_fit_reports_each_gap_without_treating_it_as_absence() {
    frozen(NOW, || {
        let mut w = Worker::new();
        w.merge(
            r#"{
            "prediction":{"hours":1},
            "measurement":{"channels":{
                "motion":{"quantity":"presence","unit":"1"},
                "empty":{"quantity":"presence","unit":"1"}
            }},
            "presence":{"provider":"PresenceHistory","zones":{
                "hall":{"measurement_key":"motion"},
                "bed":{"measurement_key":"motion","ignore_windows":[["00:00","00:00"]]},
                "office":{"measurement_key":"empty"}
            }}
        }"#,
        );
        let mut measurement = w.measurement();
        let mut prediction = Prediction::new(&w.config).unwrap();
        let status =
            eos_presencerest::register_with_status(&mut prediction, w.history.clone()).unwrap();
        let mut reading = MeasurementSample {
            key: "motion".into(),
            date_time: parse_datetime("2026-09-16T08:00:00Z").unwrap(),
            value: Some(0.),
            quality: Default::default(),
        };
        measurement.import_samples(&[reading.clone()]).unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        assert_eq!(status.borrow().missing_areas, ["office"]);
        assert_eq!(status.borrow().insufficient_areas, ["hall", "bed"]);
        assert_eq!(status.borrow().stale_areas, ["hall", "bed"]);
        assert_eq!(
            w.values(&mut prediction, "presence_comfort_office"),
            [1.; 4]
        );
        reading.date_time = parse_datetime(NOW).unwrap();
        reading.value = Some(1.);
        measurement.import_samples(&[reading.clone()]).unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        assert!(status.borrow().stale_areas.is_empty());
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall"),
            [1.; 4]
        );
        assert!(
            w.values(&mut prediction, "presence_probability_bed")
                .iter()
                .all(|p| p.is_nan())
        );
        reading.quality.status = eos_thermal::quality::SampleStatus::Invalid;
        measurement.import_samples(&[reading]).unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        assert_eq!(status.borrow().stale_areas, ["hall", "bed"]);
        assert!(
            w.values(&mut prediction, "presence_probability_hall")
                .iter()
                .all(|p| p.is_nan())
        );
        assert!(!status.borrow().has_baseline);
        assert!(status.borrow().trained_at.is_none());
    });
}

#[test]
#[ignore = "on-disk stress test, run separately with --ignored and TMPDIR under /var/tmp"]
fn live_presence_reads_past_one_hundred_thousand_sqlite_rows() {
    use eos_data::{sequence::CACHE_ROWS, store::DatabaseStore, timestamp::DbTimestamp};
    use eos_pydantic_time::objects::from_datetime;

    frozen(NOW, || {
        let mut w = Worker::new();
        let mut settings = serde_json::json!({
            "database":{"provider":"SQLite","compression_level":0},
            "prediction":{"hours":1},
            "measurement":{"channels":{}},
            "presence":{"provider":"PresenceHistory","minimum_support_days":1,"zones":{}}
        });
        // Each channel crosses the old per-key ceiling. Together they also
        // exceed the installation-wide limit without retaining the samples.
        let mut fields = Dict::new();
        for i in 0..11 {
            let key = format!("motion{i}");
            settings["measurement"]["channels"][&key] =
                serde_json::json!({"quantity":"presence","unit":"1"});
            settings["presence"]["zones"][format!("hall{i}")] =
                serde_json::json!({"measurement_key":key});
            fields.insert(Value::from(key), Value::Float(0.));
        }
        w.merge(&settings.to_string());
        let db = DatabaseStore::configured(&w.world.root, w.config.section("database").unwrap())
            .unwrap();
        let mut store = db.store("Measurement").unwrap().unwrap();
        let now = now_us() / 1_000_000;
        let mut batch = Vec::new();
        for second in now - 100_000..=now {
            let at = DbTimestamp(second);
            let row = Dict::from_str_pairs(vec![
                ("date_time".into(), from_datetime(at.to_datetime().unwrap())),
                ("configured_data".into(), Value::Dict(fields.clone())),
                ("sample_quality".into(), Value::Dict(Dict::new())),
            ]);
            batch.push((at, Value::Dict(row)));
            if batch.len() == 512 || second == now {
                store
                    .save_records("Measurement", std::mem::take(&mut batch))
                    .unwrap();
            }
        }
        let mut measurement = w.measurement();
        measurement.sequence = measurement.sequence.with_store(store);
        // A pending edit of the very last reading must win over the stored zero.
        measurement
            .sequence
            .update_value(
                &DbTimestamp(now).to_datetime().unwrap(),
                vec![("motion0".into(), Value::Float(1.))],
            )
            .unwrap();
        let mut prediction = Prediction::new(&w.config).unwrap();
        let status =
            eos_presencerest::register_with_status(&mut prediction, w.history.clone()).unwrap();
        w.refresh(&mut prediction, &mut measurement).unwrap();
        assert_eq!(
            w.values(&mut prediction, "presence_probability_hall0")[0],
            1.
        );
        // An absent sensor initializes the fitted path. Its probability
        // of a later arrival can be positive even with only zero readings.
        let unaffected = w.values(&mut prediction, "presence_probability_hall10");
        assert!(unaffected[0] < 1.);
        assert_eq!(
            unaffected,
            w.values(&mut prediction, "presence_probability_hall1")
        );
        assert!(status.borrow().missing_areas.is_empty());
        assert_eq!(status.borrow().support_days, Some(1.));
        assert!(status.borrow().has_baseline);
        assert!(status.borrow().insufficient_areas.is_empty());
        assert!(measurement.sequence.len() <= CACHE_ROWS + 1);
    });
}
