//! Replays `parity/targets/emsdiagnostics.py`, and what the reports protect.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use std::{
    fs,
    os::unix::fs::{PermissionsExt, symlink},
    path::Path,
    time::{Duration, SystemTime},
};

use eos_config::config::ConfigEos;
use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_diagnostics::{
    Coverage, CoverageWindow, Diagnostics, MAX_REPORT_BYTES, REPORT_LIMIT, config_snapshot,
    list_reports, load_report, save_report,
};
use eos_ems::{Error, Event, Failure, Stage};
use eos_parity::{Call, Case, Error as CaseError, Report, Value as Golden};
use eos_pydantic::{
    uuid::Uuid,
    value::{Dict, Value},
};
use support::World;

/// Stands for `server/rest/secrets.py`, which has cases of its own in `eos-server`.
fn redact(value: &Value) -> Option<Value> {
    let secret = |key: &str| {
        key == "token" || key == "password" || key.ends_with("_token") || key.ends_with("api_key")
    };
    Some(match value {
        Value::Dict(dict) => Value::Dict(Dict::from_str_pairs(
            dict.iter()
                .map(|(key, value)| {
                    let key = key.str();
                    let value = match value {
                        Value::Str(text) if secret(&key) && !text.is_empty() => "***".into(),
                        value => redact(value).unwrap(),
                    };
                    (key, value)
                })
                .collect(),
        )),
        Value::List(items) => Value::List(items.iter().map(|item| redact(item).unwrap()).collect()),
        value => value.clone(),
    })
}

fn config(world: &World, settings: &str) -> ConfigEos {
    let environ = [("EOS_DIR", &world.text), ("EOS_CONFIG_DIR", &world.text)]
        .map(|(key, value)| (key.to_owned(), value.clone()));
    let mut config = world
        .config(environ.into(), Dict::new(), &Dict::new())
        .unwrap();
    let Value::Dict(settings) = pyjson::loads(&world.rooted_in(settings)).unwrap() else {
        panic!("settings");
    };
    config.merge_settings_from_dict(&settings).unwrap();
    config
}

fn event(text: &str) -> Event {
    use Event::*;
    [
        RunStarted,
        AcquisitionFailed,
        PredictionStarted,
        PredictionFailed,
        OptimizationStarted,
        TaskResolved,
        OptimizationFailed,
        DispatchFailed,
    ]
    .into_iter()
    .find(|event| event.as_str() == text)
    .unwrap()
}

fn events(golden: &Golden) -> Vec<Event> {
    let Golden::List(items) = golden else {
        panic!("events");
    };
    items
        .iter()
        .map(|item| event(item.as_str().unwrap()))
        .collect()
}

fn failure(class: &str, stage: Stage, events: Vec<Event>) -> Failure {
    let class = [
        "RuntimeError",
        "KeyError",
        "ValueError",
        "PlanningRejection",
        "LegacyRepresentationError",
        "BatteryResolutionError",
        "BatterySocRangeError",
        "PredictionUpdateError",
        "ForecastCoverageError",
    ]
    .into_iter()
    .find(|known| *known == class)
    .unwrap();
    Failure {
        stage,
        events,
        error: Error::new(class, "password=hunter2"),
    }
}

fn coverage(golden: Option<&Golden>) -> Option<Coverage> {
    let Some(Golden::List(counts)) = golden else {
        return None;
    };
    let windows: Vec<_> = counts
        .chunks(5)
        .map(|window| {
            let count = |n: usize| match window[n] {
                Golden::Int(count) => count,
                _ => panic!("a count"),
            };
            CoverageWindow {
                requested_slots: count(0),
                pv: count(1),
                load: count(2),
                import_price: count(3),
                feed_in_tariff: count(4),
            }
        })
        .collect();
    Some(Coverage {
        control: windows[0],
        tail: windows[1],
    })
}

fn replay(name: &str, result: impl Fn(&Call) -> Golden) {
    let run = || -> Result<(), CaseError> {
        let mut report = Report::new();
        for call in &Case::load(name)?.calls {
            report.add(call.compare_result(result(call)));
        }
        report.finish();
        Ok(())
    };
    run().unwrap();
}

fn text<'a>(call: &'a Call, name: &str) -> &'a str {
    call.arg(name).unwrap().as_str().unwrap()
}

fn section(call: &Call) -> Golden {
    let world = World::new("snapshot");
    fs::write(world.root.join("private.json"), "{}").unwrap();
    let config = config(&world, text(call, "settings"));
    let Value::Dict(shown) = config_snapshot(&config, &redact).unwrap() else {
        panic!("a dict");
    };
    shown
        .get_str(text(call, "section"))
        .map_or(Golden::Null, |section| {
            Golden::Str(support::native_config(
                &pyjson::dumps(section, &DumpsOptions::default()).unwrap(),
            ))
        })
}

#[test]
fn snapshot() {
    replay("emsdiagnostics/snapshot", section);
}

#[test]
fn snapshot_of_the_adapters() {
    replay("emsdiagnostics/snapshot_adapter", section);
}

/// The text of a report with `*` for what differs by run, machine and configuration.
fn shown(report: &str) -> String {
    let mut lines = Vec::new();
    let mut config = false;
    for line in report.split('\n') {
        let key = line.strip_prefix("  \"").and_then(|l| l.split('"').next());
        if line == "  \"config\": {" {
            config = true;
            lines.push("  \"config\": *".to_owned());
        } else if config {
            config = line != "  },";
        } else if let Some(
            key @ ("report_id" | "timestamp" | "eos" | "python" | "os" | "os_release"),
        ) = key
        {
            lines.push(format!("  \"{key}\": \"*\","));
        } else {
            lines.push(line.to_owned());
        }
    }
    lines.join("\n")
}

#[test]
fn report_text() {
    replay("emsdiagnostics/report_text", |call| {
        let world = World::new("report");
        let config = config(&world, "{}");
        let stage = [
            Stage::Idle,
            Stage::DataAcquisition,
            Stage::Optimization,
            Stage::ControlDispatch,
        ]
        .into_iter()
        .find(|stage| stage.as_str() == text(call, "stage"))
        .unwrap();
        let failure = failure(
            text(call, "error"),
            stage,
            events(call.arg("events").unwrap()),
        );
        let coverage = coverage(call.arg("coverage").ok());
        let id = save_report(&failure, coverage.as_ref(), &config, "1.2.3", &redact).unwrap();
        let output = world.root.join("output");
        let content = String::from_utf8(load_report(Some(&output), &id).unwrap()).unwrap();
        assert!(!content.contains("hunter2"));
        assert!(content.contains("\"eos\": \"1.2.3\""));
        // The frames of a traceback exist in Python alone.
        Golden::Str(shown(&content))
    });
}

#[test]
fn listing() {
    replay("emsdiagnostics/listing", |call| {
        let world = World::new("listing");
        let output = world.root.join("output");
        let Golden::Map(files) = call.arg("files").unwrap() else {
            panic!("files");
        };
        for (name, content) in files {
            fs::create_dir_all(output.join("ems-reports")).unwrap();
            fs::write(
                output.join("ems-reports").join(name),
                content.as_str().unwrap(),
            )
            .unwrap();
        }
        let reports = quiet(|| list_reports(Some(&output))).unwrap();
        Golden::List(
            reports
                .iter()
                .map(|report| {
                    let time = eos_pydantic_time::objects::from_datetime(report.timestamp.clone());
                    let time = eos_pydantic::serialize::to_jsonable_python(&time).unwrap();
                    Golden::List(vec![
                        Golden::Str(report.report_id.hyphenated()),
                        Golden::Str(time.str()),
                    ])
                })
                .collect(),
        )
    });
}

#[test]
fn diagnose() {
    replay("emsdiagnostics/diagnose", |call| {
        let mut sut = Diagnostics::default();
        let Golden::List(runs) = call.arg("runs").unwrap() else {
            panic!("runs");
        };
        let run = |run: &Golden| {
            let Golden::Map(run) = run else {
                panic!("a run");
            };
            let failure = match run.get("error") {
                Some(Golden::Str(class)) => Some(failure(
                    class,
                    Stage::Optimization,
                    events(run.get("events").unwrap()),
                )),
                _ => None,
            };
            let scheduled = matches!(run.get("scheduled"), Some(Golden::Bool(true)));
            let unwritable = run.contains_key("unwritable");
            let saved = sut.finished(
                failure.as_ref(),
                coverage(run.get("coverage")).as_ref(),
                scheduled,
                |_, coverage| {
                    let covered = coverage.is_some();
                    if unwritable {
                        Err(covered)
                    } else {
                        Ok(covered)
                    }
                },
            );
            let covered = matches!(saved, Some(Ok(true) | Err(true)));
            Golden::map([
                ("saved".to_owned(), Golden::Bool(saved.is_some())),
                ("coverage".to_owned(), Golden::Bool(covered)),
                ("id".to_owned(), Golden::Bool(matches!(saved, Some(Ok(_))))),
            ])
        };
        Golden::List(runs.iter().map(run).collect())
    });
}

fn save(config: &ConfigEos) -> std::io::Result<Uuid> {
    let failure = failure("RuntimeError", Stage::DataAcquisition, vec![]);
    quiet(|| save_report(&failure, None, config, "1", &redact))
}

/// The result of `run`, which must log nothing.
fn quiet<R>(run: impl FnOnce() -> R) -> R {
    let (result, messages) = eos_log::capture(eos_log::Level::Debug, run);
    assert_eq!(messages, []);
    result
}

fn names(folder: &Path) -> Vec<String> {
    let mut names: Vec<_> = fs::read_dir(folder)
        .unwrap()
        .map(|entry| entry.unwrap().file_name().into_string().unwrap())
        .collect();
    names.sort();
    names
}

#[test]
fn only_the_oldest_report_is_replaced_and_files_are_private() {
    let world = World::new("rotation");
    let config = config(&world, "{}");
    let folder = world.root.join("output/ems-reports");
    let mut kept = vec!["other.json".to_owned()];
    for n in 0..REPORT_LIMIT as u64 {
        let name = format!("{}.json", save(&config).unwrap().hyphenated());
        let file = fs::File::open(folder.join(&name)).unwrap();
        file.set_modified(SystemTime::UNIX_EPOCH + Duration::from_secs(n))
            .unwrap();
        assert_eq!(file.metadata().unwrap().permissions().mode() & 0o777, 0o600);
        if n > 0 {
            kept.push(name);
        }
    }
    let mode = fs::metadata(&folder).unwrap().permissions().mode();
    assert_eq!(mode & 0o777, 0o700);
    fs::write(folder.join("other.json"), "{}").unwrap();
    kept.push(format!("{}.json", save(&config).unwrap().hyphenated()));
    kept.sort();
    assert_eq!(names(&folder), kept);
}

#[test]
fn links_large_and_unreadable_files_are_refused() {
    let world = World::new("refused");
    let config = config(&world, "{}");
    let output = world.root.join("output");
    let folder = output.join("ems-reports");
    let id = Uuid([7; 16]);
    let name = format!("{}.json", id.hyphenated());
    let content = format!(
        r#"{{"report_id":"{}","timestamp":"2026-12-24T12:00:00Z"}}"#,
        id.hyphenated()
    );
    let missing = |output: &Path| load_report(Some(output), &id).unwrap_err().kind();
    let not_found = std::io::ErrorKind::NotFound;
    assert_eq!(missing(&output), not_found);
    assert!(list_reports(None).unwrap().is_empty());
    assert_eq!(load_report(None, &id).unwrap_err().kind(), not_found);

    // A linked folder is neither read nor written.
    let target = world.root.join("target");
    fs::create_dir_all(&target).unwrap();
    fs::create_dir_all(&output).unwrap();
    fs::write(target.join(&name), &content).unwrap();
    symlink(&target, &folder).unwrap();
    assert!(save(&config).is_err());
    assert!(list_reports(Some(&output)).is_err());
    assert_ne!(missing(&output), not_found);
    assert_eq!(names(&target), std::slice::from_ref(&name));
    fs::remove_file(&folder).unwrap();

    // Nor is a file in its place.
    fs::write(&folder, "").unwrap();
    assert!(save(&config).is_err());
    assert!(list_reports(Some(&output)).is_err());
    assert_ne!(missing(&output), not_found);
    fs::remove_file(&folder).unwrap();

    // A linked report is no report.
    fs::create_dir(&folder).unwrap();
    symlink(target.join(&name), folder.join(&name)).unwrap();
    assert_eq!(missing(&output), not_found);
    assert!(quiet(|| list_reports(Some(&output))).unwrap().is_empty());
    fs::remove_file(folder.join(&name)).unwrap();

    // One that is too large is left out of the list, with a warning.
    let file = fs::File::create(folder.join(&name)).unwrap();
    file.set_len(MAX_REPORT_BYTES + 1).unwrap();
    assert!(load_report(Some(&output), &id).is_err());
    let (reports, warnings) =
        eos_log::capture(eos_log::Level::Debug, || list_reports(Some(&output)));
    assert!(reports.unwrap().is_empty());
    let expected = format!("Could not read EMS diagnostic report {}", id.hyphenated());
    assert_eq!(warnings.len(), 1);
    assert_eq!(warnings[0].message, expected);
}

#[test]
fn damaged_files_hide_no_valid_report_from_the_list() {
    let world = World::new("damaged");
    let output = world.root.join("output");
    let folder = output.join("ems-reports");
    fs::create_dir_all(&folder).unwrap();
    // The newest first: 150 damaged files, then 120 valid reports.
    let start = SystemTime::now();
    for n in 0..270_u16 {
        let [high, low] = n.to_be_bytes();
        let id = Uuid([7, 7, 7, 7, 7, 7, 0x47, 7, 0x87, 7, 7, 7, 7, 7, high, low]).hyphenated();
        let content = format!(r#"{{"report_id":"{id}","timestamp":"2026-12-24T12:00:00Z"}}"#);
        let path = folder.join(format!("{id}.json"));
        fs::write(&path, if n < 150 { "{" } else { &content }).unwrap();
        let file = fs::File::open(&path).unwrap();
        file.set_modified(start - Duration::from_secs(n.into()))
            .unwrap();
    }
    let reports = quiet(|| list_reports(Some(&output))).unwrap();
    let shown: Vec<_> = reports
        .iter()
        .map(|report| u16::from_be_bytes([report.report_id.0[14], report.report_id.0[15]]))
        .collect();
    assert_eq!(shown, (150..250).collect::<Vec<_>>());
}

#[test]
fn settings_that_cannot_be_masked_are_not_saved() {
    let world = World::new("unmasked");
    let config = config(&world, "{}");
    let failure = failure("RuntimeError", Stage::Idle, vec![]);
    assert!(save_report(&failure, None, &config, "1", &|_| None).is_err());
    assert!(!world.root.join("output").exists());
}

#[test]
fn names_of_rooms_and_vehicles_stay_private() {
    let world = World::new("home");
    let config = config(
        &world,
        r#"{"eosdash":{"home":{}},"prediction":{"weather_fallback_providers":["BrightSky"]}}"#,
    );
    let Value::Dict(shown) = config_snapshot(&config, &redact).unwrap() else {
        panic!("a dict");
    };
    let section = |name| shown.get_str(name).unwrap().repr();
    assert!(!section("eosdash").contains("home"));
    assert!(section("prediction").contains("BrightSky"));
}
