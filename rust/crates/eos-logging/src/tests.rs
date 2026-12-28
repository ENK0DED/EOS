//! Offline REST replays and live sink checks using a temporary ConfigEOS.

#[path = "../../eos-config/tests/support/mod.rs"]
mod support;

use std::fs;
use std::io::{self, Write};
use std::os::unix::fs::{PermissionsExt, symlink};
use std::sync::{Arc, Mutex};

use eos_config::config::ConfigEos;
use eos_core::logread;
use eos_http::app::{App, Reply};
use eos_http::eosroutes::ROUTES;
use eos_http::log::{Level, LogRecord, LogSink, MemoryLog};
use eos_http::request::Request;
use eos_http::response::Response;
use eos_pydantic::value::{Dict, Value};
use serde_json::Value as Json;

use super::{Error, Logger, files, handle};

fn config(world: &support::World) -> ConfigEos {
    world
        .config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap()
}

fn get(config: &ConfigEos, target: &str) -> Response {
    let (path, query) = target.split_once('?').unwrap_or((target, ""));
    let row = ROUTES
        .iter()
        .find(|row| row.0 == "GET" && row.1 == path)
        .unwrap();
    let request = Request {
        method: "GET".into(),
        scheme: "http".into(),
        path: path.into(),
        raw_path: path.as_bytes().into(),
        query_string: query.as_bytes().into(),
        headers: vec![(b"host".to_vec(), b"localhost:8503".to_vec())],
        ..Request::default()
    };
    match handle(row, request.clone(), config) {
        Ok(Reply::Response(response)) => response,
        Ok(Reply::Content(_)) => panic!("expected JSONResponse"),
        Err(raised) => App::new(Arc::new(MemoryLog::default())).raised(&raised, &request),
    }
}

fn replay(case: &str, count: usize) {
    let world = support::World::new("log-replay");
    let case: Json = serde_json::from_str(case).unwrap();
    if let Some(text) = case["setup"]["files"]["output/eos.log"]["text"].as_str() {
        fs::create_dir_all(world.root.join("output")).unwrap();
        fs::write(world.root.join("output/eos.log"), text).unwrap();
    }
    let config = config(&world);
    let mut compared = 0;
    let mut differ = Vec::new();
    for exchange in case["exchanges"].as_array().unwrap() {
        let target = exchange["request"]["target"].as_str().unwrap();
        if !target.starts_with("/v1/logging/log") {
            continue;
        }
        assert_eq!(exchange["request"]["method"], "GET");
        let actual = get(&config, target);
        let expected = &exchange["response"];
        let mut same = expected["status"] == actual.status
            && expected["body"]["text"] == String::from_utf8(actual.body.clone()).unwrap();
        let headers = expected["headers"].as_array().unwrap();
        same &= actual.headers.len() == headers.len()
            && headers.iter().all(|pair| {
                actual.header(pair[0].as_str().unwrap()) == pair[1].as_str().map(str::as_bytes)
            });
        if !same {
            let body = String::from_utf8_lossy(&actual.body).into_owned();
            differ.push(format!("{target}: {} {body}", actual.status));
        }
        compared += 1;
    }
    assert_eq!(compared, count);
    assert_eq!(differ, Vec::<String>::new());
}

#[test]
fn recorded_requests() {
    replay(
        include_str!("../../../../parity/rest/golden/a/logging.json"),
        1,
    );
    replay(
        include_str!("../../../../parity/rest/golden/a/logging_file.json"),
        13,
    );
    replay(
        include_str!("../../../../parity/rest/golden/b/config.json"),
        2,
    );
}

#[derive(Clone, Default)]
struct Console(Arc<Mutex<Vec<u8>>>);
impl Write for Console {
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        self.0.lock().unwrap().write(data)
    }
    fn flush(&mut self) -> io::Result<()> {
        Ok(())
    }
}

impl Console {
    fn logger(&self, env: Option<&str>) -> Logger {
        Logger::with_console(env.map(str::to_owned), Box::new(self.clone()), false)
    }
    fn text(&self) -> String {
        String::from_utf8(self.0.lock().unwrap().clone()).unwrap()
    }
}

fn set(config: &mut ConfigEos, key: &str, value: &str) {
    config.set_nested_value(key, &Value::from(value)).unwrap();
}

#[test]
fn reconfigure_levels_directory_and_reset() {
    let world = support::World::new("log-levels");
    let mut config = config(&world);
    let console = Console::default();
    let logger = console.logger(None);
    logger.update(&config).unwrap();
    logger.update(&config).unwrap();
    assert_eq!(console.text().lines().count(), 1);
    assert!(
        console
            .text()
            .contains("Logger reconfigured - console: INFO, file: None.")
    );
    assert!(matches!(
        config.get_nested_value("logging/console_level"),
        Ok(Value::None)
    ));
    let first = world.root.join("output/eos.log");
    assert!(!first.exists());

    set(&mut config, "logging/console_level", "warning");
    set(&mut config, "logging/file_level", "debug");
    logger.update(&config).unwrap();
    logger.event(Level::Debug, "debug only");
    logger.event(Level::Warning, "warning visible");
    let text = fs::read_to_string(&first).unwrap();
    assert_eq!(text.lines().count(), 3);
    assert!(text.contains("debug only"));
    assert!(!console.text().contains("debug only"));
    assert!(console.text().contains(" | WARNING  | server:server:"));
    assert!(console.text().contains("warning visible"));
    assert_eq!(first.metadata().unwrap().permissions().mode() & 0o077, 0);

    set(&mut config, "general/data_output_subpath", "new-output");
    set(&mut config, "logging/file_level", "error");
    logger.update(&config).unwrap();
    logger.event(Level::Info, "quiet");
    logger.ems_error("OPTIMIZATION");
    let second = world.root.join("new-output/eos.log");
    let line = fs::read_to_string(&second).unwrap();
    assert_eq!(line.lines().count(), 1);
    assert!(line.contains("Energy management failed - phase OPTIMIZATION"));
    assert_eq!(fs::read_to_string(&first).unwrap(), text);
    set(&mut config, "logging/file_level", "NONE");
    logger.update(&config).unwrap();
    logger.event(Level::Error, "disabled");
    assert_eq!(fs::read_to_string(&second).unwrap(), line);
    assert_eq!(get(&config, "/v1/logging/log").status, 200);
    config.reset_settings().unwrap();
    logger.update(&config).unwrap();
    assert!(matches!(
        config.get_nested_value("logging/console_level"),
        Ok(Value::None)
    ));
    logger.event(Level::Info, "after reset");
    assert!(console.text().contains("after reset"));
    assert_eq!(fs::read_to_string(first).unwrap(), text);
}

#[test]
fn sensitive_details_never_reach_the_sinks_or_readback() {
    let world = support::World::new("log-readback");
    let config = config(&world);
    let console = Console::default();
    let log = Arc::new(console.logger(Some("debug")));
    log.update(&config).unwrap();
    for field in ["console_level", "file_level"] {
        // The level of the environment is used, but not written to the settings.
        assert!(matches!(
            config.get_nested_value(&format!("logging/{field}")),
            Ok(Value::None)
        ));
    }
    let app = App::new(log.clone());
    app.log.log(LogRecord::uvicorn_access(
        r#"private:1 - "GET /private?token=private HTTP/1.1" 200"#,
    ));
    app.log
        .log(LogRecord::uvicorn_error("private", "private", "private"));
    app.log.exception("RequestValidationError", "private");
    app.log.log(LogRecord::loguru(Level::Debug, "private"));
    log.ems_diagnostics(&[
        "Prediction update failed - phase test:\nhttps://example.org/private failed".into(),
        "Adapter update failed: no answer".into(),
        "No recent state of charge of battery 'bat1'; planned as 0 %.".into(),
        "The thermal plan is valid for 900 s".into(),
        "Optimization notification to http://example.org works again.".into(),
    ]);
    log.ems_error("private");
    app.log.log(LogRecord::loguru(
        Level::Error,
        "Selected prediction provider failed",
    ));
    app.log.log(LogRecord::loguru(
        Level::Warning,
        "Forced update of disabled prediction provider failed",
    ));
    eos_log::with_sink(Some(log.clone()), || {
        eos_log::debug!("config.config", "private");
        eos_log::info!("config.config", "private");
        eos_log::warning!(
            "config.configmigrate",
            "The entity ids of 'old' have to be changed"
        );
        eos_log::error!(
            "core.dataabc",
            "Provider ElecPriceFixed fails on update - enabled=True"
        );
    });
    log.event(Level::Info, "café 🦀");
    let file = fs::read_to_string(world.root.join("output/eos.log")).unwrap();
    let response = get(&config, "/v1/logging/log");
    assert_eq!(response.status, 200);
    let returned = String::from_utf8(response.body).unwrap();
    for text in [console.text(), file.clone(), returned.clone()] {
        assert!(!text.contains("private"));
        assert!(text.contains("GET request - HTTP 200"));
        assert!(text.contains("Request validation failed"));
        assert!(text.contains("Prediction update failed"));
        assert!(text.contains("https://example.org failed"));
        assert!(text.contains("The thermal plan is valid for 900 s"));
        assert!(text.contains("Provider ElecPriceFixed fails on update"));
        assert!(text.contains("Selected prediction provider failed"));
        assert!(text.contains("Forced update of disabled prediction provider failed"));
        assert!(text.contains("Adapter update failed"));
        assert!(text.contains("The entity ids of 'old' have to be changed"));
        assert!(text.contains("battery 'bat1'; planned as 0 %."));
        assert!(text.contains("café 🦀"));
    }
    let records: Vec<Json> = file
        .lines()
        .map(|line| serde_json::from_str(line).unwrap())
        .collect();
    assert_eq!(records.len(), 16);
    assert_eq!(
        serde_json::from_str::<Vec<Json>>(&returned).unwrap(),
        records
    );
    assert_eq!(records[1]["record"]["extra"]["request_id"], "app");
    assert_eq!(records[1]["record"]["level"]["no"], 20);
    assert_eq!(records[1]["record"]["name"], "uvicorn.access");
    assert!(records[1]["record"]["time"]["timestamp"].is_number());
    assert_eq!(records[3]["record"]["level"]["name"], "ERROR");
    let nested = get(&config, "/v1/logging/log?level=INFO&contains=GET");
    let matches: Vec<Json> = serde_json::from_slice(&nested.body).unwrap();
    assert!(matches.contains(&records[1]));
    assert!(
        matches
            .iter()
            .all(|r| r["record"]["level"]["name"] == "INFO"
                && r["record"]["message"].as_str().unwrap().contains("GET"))
    );
    let selected = get(
        &config,
        "/v1/logging/log?level=INFO&component=uvicorn.access&contains=GET&view=flat",
    );
    let rows: Vec<Json> = serde_json::from_slice(&selected.body).unwrap();
    assert!(!rows.is_empty());
    assert!(rows.iter().all(|r| r["name"] == "uvicorn.access"
        && r["level"]["name"] == "INFO"
        && r["message"].as_str().unwrap().contains("GET")
        && r["time"].is_string()));
    let newest = get(&config, "/v1/logging/log?tail=true&limit=1&view=flat");
    let newest: Vec<Json> = serde_json::from_slice(&newest.body).unwrap();
    assert_eq!(newest.len(), 1);
    assert_eq!(newest[0]["message"], "café 🦀");
}

/// The messages of the library crates, on the way through the process sink.
#[test]
fn no_output_shows_what_the_configuration_holds() {
    let world = support::World::new("log-private");
    let mut config = config(&world);
    let console = Console::default();
    let logger = Arc::new(console.logger(Some("debug")));
    logger.update(&config).unwrap();
    let write = |text: &str| {
        eos_log::with_sink(Some(logger.clone()), || {
            eos_log::error!("prediction.elecprice", "{text}");
        });
    };
    set(
        &mut config,
        "adapter/homeassistant/token",
        "first-line\nsecond-line",
    );
    for (key, value) in [("latitude", 48.137_154), ("longitude", 11.576_124)] {
        config
            .set_nested_value(&format!("general/{key}"), &Value::from(value))
            .unwrap();
    }
    let base_url = "http://house.example.org:8123";
    set(&mut config, "pvforecast/homeassistant/base_url", base_url);
    // The settings of the log are the same: the new values count all the same.
    logger.update(&config).unwrap();
    write("one: first-line\nsecond-line, 'first-line\\nsecond-line'");
    write("two: https://eos:pw@ha.local:8123/api?key=1 at 48.1372, 11.5761");
    write(&format!("three: {}/measurement.json", world.text));
    set(&mut config, "adapter/homeassistant/token", "another-token");
    logger.update(&config).unwrap();
    write("four: first-line\nsecond-line another-token");
    // What the request for the PV entity logs without a connection.
    write(
        "six: HTTPConnectionPool(host='house.example.org', port=8123): Max retries exceeded \
         (Caused by NameResolutionError(\"Failed to resolve 'house.example.org'\"))",
    );
    // A long message is cut, and says so.
    write(&format!("five: {}another-token", "x ".repeat(600_000)));

    let file = fs::read_to_string(world.root.join("output/eos.log")).unwrap();
    let returned = String::from_utf8(get(&config, "/v1/logging/log").body).unwrap();
    for text in [console.text(), file, returned] {
        for private in [
            "first-line",
            "second-line",
            "pw@",
            "/api",
            "48.13",
            "11.57",
            "another-",
            "house",
            &world.text,
        ] {
            assert!(!text.contains(private), "{private}");
        }
        for kept in [
            "one: ***, '***",
            "two: https://ha.local:8123 at ***, ***",
            "three: <data>/measurement.json",
            "four: *** ***",
            "five: x x",
            "x ... (cut: ",
            "six: HTTPConnectionPool(host='<host>', port=8123)",
        ] {
            assert!(text.contains(kept), "{kept}");
        }
    }
}

#[test]
fn environment_validation_and_unsafe_files() {
    let world = support::World::new("log-files");
    let mut config = config(&world);
    let console = Console::default();
    assert_eq!(get(&config, "/v1/logging/log").status, 404);
    console.logger(Some("private")).update(&config).unwrap();
    assert!(!console.text().contains("private"));
    for sink in ["console", "file"] {
        assert!(
            console
                .text()
                .contains(&format!("Invalid {sink} log level - forced to INFO."))
        );
    }
    fs::remove_file(world.root.join("output/eos.log")).unwrap();
    let logger = console.logger(Some("none"));
    logger.update(&config).unwrap();
    assert!(!world.root.join("output/eos.log").exists());
    fs::create_dir_all(world.root.join("output")).unwrap();
    let log = world.root.join("output/eos.log");
    let target = world.root.join("private");
    fs::write(&target, r#"{"token":"private"}"#).unwrap();
    symlink(&target, &log).unwrap();
    set(&mut config, "logging/file_level", "DEBUG");
    for _ in 0..2 {
        assert_eq!(logger.update(&config), Err(Error::File));
        let response = get(&config, "/v1/logging/log");
        assert_eq!(response.status, 500);
        assert!(
            !String::from_utf8(response.body)
                .unwrap()
                .contains("private")
        );
        fs::remove_file(&log).unwrap();
        fs::hard_link(&target, &log).unwrap();
    }
    assert_eq!(
        fs::read_to_string(&target).unwrap(),
        r#"{"token":"private"}"#
    );
    fs::remove_file(&log).unwrap();
    logger.update(&config).unwrap();
    assert!(
        fs::read_to_string(log)
            .unwrap()
            .contains("Logger reconfigured")
    );
}

#[test]
fn rotate_sparse_log_and_prune_only_expired_archives() {
    let world = support::World::new("log-rotate");
    let config = config(&world);
    let logger = Console::default().logger(Some("INFO"));
    logger.update(&config).unwrap();
    let dir = world.root.join("output");
    let log = dir.join("eos.log");
    fs::OpenOptions::new()
        .write(true)
        .open(&log)
        .unwrap()
        .set_len(files::ROTATION + 2_000_000)
        .unwrap();
    assert_eq!(get(&config, "/v1/logging/log").status, 500);
    let expired = dir.join("eos.2001-01-02_03-04-05_000000.log");
    let keep = dir.join("eos.notes.log");
    for path in [&expired, &keep] {
        fs::File::create(path)
            .unwrap()
            .set_modified(std::time::UNIX_EPOCH)
            .unwrap();
    }
    logger.event(Level::Info, "rotated");
    assert!(!expired.exists());
    assert!(keep.exists());
    assert!(
        fs::read_dir(dir)
            .unwrap()
            .flatten()
            .any(|entry| entry.metadata().unwrap().len() == files::ROTATION + 2_000_000)
    );
    let line = fs::read_to_string(log).unwrap();
    assert_eq!(line.lines().count(), 1);
    assert!(line.contains("rotated"));
}

#[test]
fn wide_limits_tail_and_serialization_errors() {
    let world = support::World::new("log-values");
    let config = config(&world);
    fs::create_dir_all(world.root.join("output")).unwrap();
    let log = world.root.join("output/eos.log");
    fs::write(&log, "{\"a\":1}\n{\"a\":2}\n{\"a\":3}\n").unwrap();
    for (query, expected) in [
        (
            "limit=99999999999999999999999999",
            r#"[{"a":1},{"a":2},{"a":3}]"#,
        ),
        ("limit=-99999999999999999999999999", r#"[{"a":1}]"#),
        (
            "limit=-99999999999999999999999999&tail=true",
            r#"[{"a":3}]"#,
        ),
        ("tail=on&limit=1", r#"[{"a":3}]"#),
        ("tail=on&limit=2", r#"[{"a":2},{"a":3}]"#),
    ] {
        assert_eq!(
            get(&config, &format!("/v1/logging/log?{query}")).body,
            expected.as_bytes()
        );
    }
    fs::write(&log, b"\xff\n").unwrap();
    assert_eq!(get(&config, "/v1/logging/log").body, b"[]");
    // Upstream raises for such a line in tail mode only.
    assert_eq!(get(&config, "/v1/logging/log?tail=true").status, 400);
    fs::write(&log, "[1]\n").unwrap();
    assert_eq!(get(&config, "/v1/logging/log").status, 500);
    fs::write(&log, r#"{"value":NaN}"#).unwrap();
    assert_eq!(get(&config, "/v1/logging/log").status, 400);
    assert_eq!(get(&config, "/v1/logging/log?level=INFO").body, b"[]");
}

#[test]
fn explicit_environment_levels_override_fallback_and_concurrent_lines_stay_whole() {
    let world = support::World::new("log-environment");
    let config = world
        .config(
            vec![
                ("EOS_DIR".into(), world.text.clone()),
                ("EOS_CONFIG_DIR".into(), world.text.clone()),
                ("EOS_LOGGING__CONSOLE_LEVEL".into(), "critical".into()),
                ("EOS_LOGGING__LEVEL".into(), "debug".into()),
                ("EOS_LOGGING__FILE_LEVEL".into(), "trace".into()),
            ],
            Dict::new(),
            &Dict::new(),
        )
        .unwrap();
    let console = Console::default();
    let logger = console.logger(Some("debug"));
    logger.update(&config).unwrap();
    std::thread::scope(|scope| {
        for _ in 0..3 {
            scope.spawn(|| {
                logger.trace("trace");
                logger.event(Level::Error, "error");
                logger.critical("critical");
            });
        }
    });
    let text = console.text();
    assert_eq!(text.lines().count(), 3);
    assert!(text.lines().all(|line| line.ends_with(" - critical")));
    let response = get(&config, "/v1/logging/log");
    let records: Vec<Json> = serde_json::from_slice(&response.body).unwrap();
    assert_eq!(records.len(), 10);
    for level in ["TRACE", "ERROR", "CRITICAL"] {
        assert_eq!(
            records
                .iter()
                .filter(|item| item["record"]["level"]["name"] == level)
                .count(),
            3
        );
    }
}

#[test]
fn polling_requests_are_debug_and_bounds_use_the_zone_of_the_location() {
    let world = support::World::new("log-polling");
    let mut config = config(&world);
    set(&mut config, "logging/file_level", "DEBUG");
    let console = Console::default();
    let logger = console.logger(None);
    logger.update(&config).unwrap();
    for path in ["/v1/health", "/eosdash/footer", "/v1/config"] {
        let line = format!(r#"127.0.0.1:1 - "GET {path} HTTP/1.1" 200"#);
        LogSink::log(&logger, LogRecord::uvicorn_access(&line));
    }
    assert_eq!(console.text().matches("GET request").count(), 1);
    let count = |query: &str| {
        let body = get(&config, &format!("/v1/logging/log?{query}")).body;
        serde_json::from_slice::<Vec<Json>>(&body).unwrap().len()
    };
    assert_eq!(count("contains=get%20request"), 3);
    assert_eq!(count("contains=GET&level=debug"), 2);

    config
        .set_nested_value("general/latitude", &Value::from(52.52))
        .unwrap();
    config
        .set_nested_value("general/longitude", &Value::from(13.405))
        .unwrap();
    // 00:30 in Berlin.
    let log = world.root.join("output/eos.log");
    fs::write(
        &log,
        r#"{"record": {"time": {"repr": "", "timestamp": 1767223800.0}}}"#,
    )
    .unwrap();
    let count = |query: &str| {
        let response = get(&config, &format!("/v1/logging/log?{query}"));
        serde_json::from_slice::<Vec<Json>>(&response.body)
            .unwrap()
            .len()
    };
    assert_eq!(count("from_time=2026-01-01T00:15"), 1);
    assert_eq!(count("from_time=2026-01-01T00:45"), 0);
    assert_eq!(count("from_time=2026-01-01T00:15Z"), 0);
}

#[test]
fn memory_of_a_request_is_bounded() {
    let world = support::World::new("log-bounds");
    let config = config(&world);
    fs::create_dir_all(world.root.join("output")).unwrap();
    let log = world.root.join("output/eos.log");
    let status = |query: &str| get(&config, &format!("/v1/logging/log?limit=2{query}")).status;
    let longest = logread::MAX_LINE;
    let line = |length: usize| format!("{{\"a\":\"{}\"}}\n", "x".repeat(length - 8));
    for (text, filter, forward, tail) in [
        (line(longest), "", 200, 200),
        (line(longest + 1), "", 500, 500),
        // Without any line end.
        ("x".repeat(longest + 1), "", 500, 500),
        // A long line that is not reached.
        ("{}\n".repeat(2) + &line(longest + 1), "", 200, 500),
        (line(longest + 1) + &"{}\n".repeat(2), "", 500, 200),
        ("{}\n".repeat(logread::MAX_LINES), "&contains=x", 200, 200),
        (
            "{}\n".repeat(logread::MAX_LINES + 1),
            "&contains=x",
            500,
            500,
        ),
        ("\n".repeat(logread::MAX_LINES + 1), "", 500, 500),
        ("{}\n".repeat(logread::MAX_LINES + 1), "", 200, 200),
    ] {
        fs::write(&log, &text).unwrap();
        let start = &text[..text.len().min(8)];
        assert_eq!(status(filter), forward, "{} {start:?}", text.len());
        assert_eq!(
            status(&format!("{filter}&tail=true")),
            tail,
            "{} {start:?}",
            text.len()
        );
    }
}
