//! Replays the golden cases of `parity/targets/httpcontrol.py`: the control routes of the
//! REST cases (`eos_http::parity::control_routes`) on an application with the handlers of
//! `error.py`, and a retention manager with the stand-in jobs of the recorder.
//!
//! Each answer is compared in full (status, headers, body, the class of an exception
//! raised out of the application), with the instants the clock route set, the loguru
//! lines (level, message without the endpoint context, exception class) and what the
//! jobs and hooks noted.

use std::sync::{Arc, Mutex, PoisonError};

use eos_http::app::App;
use eos_http::log::{Level, LogSink, MemoryLog};
use eos_http::parity::{Pins, control_routes};
use eos_http::pyurl;
use eos_http::request::Request;
use eos_http::retention::{HookFn, JobFn, PyException, PyNum, RetentionManager};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;

/// An instant no recorded request sets: the clock before the first request.
const START_US: i64 = 1_789_546_830_123_456;

type Notes = Arc<Mutex<Vec<String>>>;

fn note(notes: &Notes, text: String) {
    notes
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(text);
}

fn text(value: &Golden) -> String {
    match value {
        Golden::Str(text) => text.clone(),
        other => panic!("not a str: {}", other.describe()),
    }
}

fn list(value: &Golden) -> &[Golden] {
    match value {
        Golden::List(items) => items,
        other => panic!("not a list: {}", other.describe()),
    }
}

/// `_job(name, kind, events)` of the recorder.
fn job(name: &str, kind: &str, events: &Notes) -> (JobFn, Option<HookFn>) {
    let ran = format!("run {name}");
    let run = {
        let events = events.clone();
        let fails = kind.starts_with("fail");
        move || {
            note(&events, ran.clone());
            if fails {
                Err(PyException::new("ValueError", "job failed"))
            } else {
                Ok(())
            }
        }
    };
    let func = if kind == "async-ok" {
        let run = Arc::new(run);
        JobFn::Async(Arc::new(move || {
            let run = run.clone();
            Box::pin(async move { run() })
        }))
    } else {
        JobFn::Sync(Arc::new(run))
    };
    let hook = match kind {
        "fail-hook" => {
            let events = events.clone();
            let name = name.to_owned();
            Some(HookFn::Sync(Arc::new(move |error: PyException| {
                note(&events, format!("hook {name} {}", error.repr()));
                Ok(())
            })))
        }
        "fail-hook-raises" => Some(HookFn::Sync(Arc::new(|_error: PyException| {
            Err(PyException::new("KeyError", "hook"))
        }))),
        _ => None,
    };
    (func, hook)
}

fn interval(value: &Golden) -> Value {
    match value {
        Golden::Null => Value::None,
        Golden::Int(number) => Value::from(*number),
        Golden::Float(number) => Value::Float(*number),
        other => panic!("not an interval: {}", other.describe()),
    }
}

/// The retention manager of `jobs` (`config.__getitem__` as its getter).
fn manager(jobs: &[Golden], events: &Notes, log: Arc<dyn LogSink>) -> RetentionManager {
    let config: Arc<Vec<(String, Value)>> = Arc::new(
        jobs.iter()
            .map(|spec| {
                let spec = list(spec);
                (format!("interval.{}", text(&spec[0])), interval(&spec[2]))
            })
            .collect(),
    );
    let getter = Arc::new(move |key: &str| {
        config
            .iter()
            .find(|(name, _)| name == key)
            .map(|(_, value)| value.clone())
            .ok_or_else(|| PyException::new("KeyError", key))
    });
    let manager = RetentionManager::new(getter, PyNum::Float(10.0), Arc::new(|| 0.0), log);
    for spec in jobs {
        let spec = list(spec);
        let name = text(&spec[0]);
        let (func, hook) = job(&name, &text(&spec[1]), events);
        let attr = format!("interval.{name}");
        manager
            .register(&name, func, &attr, PyNum::Float(300.0), hook, None)
            .unwrap_or_else(|error| panic!("{}", error.error.str()));
    }
    manager
}

fn request_of(request: &[Golden]) -> Request {
    let target = text(&request[1]).into_bytes();
    let mut headers = vec![(b"host".to_vec(), b"localhost:8503".to_vec())];
    for pair in list(&request[2]) {
        let pair = list(pair);
        headers.push((
            text(&pair[0]).to_ascii_lowercase().into_bytes(),
            text(&pair[1]).into_bytes(),
        ));
    }
    Request {
        method: text(&request[0]),
        http_version: "1.1".to_owned(),
        scheme: "http".to_owned(),
        path: pyurl::decode_latin1(&target),
        raw_path: target,
        headers,
        body: text(&request[3]).into_bytes(),
        server: Some(("127.0.0.1".to_owned(), 8503)),
        client: Some(("127.0.0.1".to_owned(), 50000)),
        ..Request::default()
    }
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "DEBUG",
        Level::Info => "INFO",
        Level::Warning => "WARNING",
        Level::Error => "ERROR",
    }
}

/// `answer(jobs, requests)` of the recorder.
fn answer(jobs: &Golden, requests: &[Golden]) -> Golden {
    let log = Arc::new(MemoryLog::default());
    let sink: Arc<dyn LogSink> = log.clone();
    let events: Notes = Arc::new(Mutex::new(Vec::new()));
    let pins = Pins::new(START_US);
    if let Golden::List(jobs) = jobs {
        pins.set_retention_manager(manager(jobs, &events, sink.clone()));
        // The recorder registers the jobs before it listens to the log.
        let _ = log.take();
    }
    let mut app = App::new(sink);
    app.insert_front(control_routes(&pins).unwrap_or_else(|error| panic!("{error}")));
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let mut answers = Vec::new();
    let mut clock = Vec::new();
    let mut raised_out = Vec::new();
    for request in requests {
        let before = pins.now_us();
        let response = runtime.block_on(app.handle(request_of(list(request))));
        // The recorder notes each call of `set_clock`; an instant equal to the one
        // before is no call here (no recorded request sets the clock twice in a row).
        if pins.now_us() != before {
            clock.push(Golden::Int(pins.now_us()));
        }
        let mut raised = Golden::Null;
        for record in log.take() {
            if record.logger == "uvicorn.error" {
                if let Some((class, _)) = &record.exception {
                    raised = Golden::Str(class.clone());
                }
                continue;
            }
            let message = match record.message.split_once("\n\n  Endpoint: ") {
                Some((before, _)) => before.to_owned(),
                None => record.message.clone(),
            };
            raised_out.push(Golden::List(vec![
                Golden::Str(level_name(record.level).to_owned()),
                Golden::Str(message),
                record
                    .exception
                    .map_or(Golden::Null, |(class, _)| Golden::Str(class)),
            ]));
        }
        answers.push(Golden::List(vec![
            Golden::Int(i64::from(response.status)),
            Golden::List(
                response
                    .headers
                    .iter()
                    .map(|(name, value)| {
                        Golden::List(vec![
                            Golden::Str(name.clone()),
                            Golden::Str(pyurl::decode_latin1(value)),
                        ])
                    })
                    .collect(),
            ),
            Golden::Bytes(response.body),
            raised,
        ]));
    }
    let events = events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|event| Golden::Str(event.clone()))
        .collect();
    Golden::map([
        ("answers", Golden::List(answers)),
        ("clock", Golden::List(clock)),
        ("log", Golden::List(raised_out)),
        ("events", Golden::List(events)),
    ])
}

fn replay(name: &str) -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let result = answer(call.arg("jobs")?, list(call.arg("requests")?));
        report.add(call.compare_result(result));
    }
    report.finish();
    Ok(())
}

#[test]
fn clock_route() -> Result<(), Error> {
    replay("http/control/answer_clock")
}

#[test]
fn step_route() -> Result<(), Error> {
    replay("http/control/answer_step")
}

#[test]
fn the_pinned_context_is_utc_whatever_the_host_zone() {
    // `parity/rest/serve.py` restarts a pinned server with `TZ=UTC`
    // (`parity/record.py`): the handlers see UTC also when the server is started under
    // another zone. The check runs in a child process of this test under
    // `TZ=Europe/Berlin`.
    const CHILD: &str = "EOS_HTTP_PINNED_ZONE_CHILD";
    let local_now = || {
        let pins = eos_http::parity::Pins::new(0);
        eos_time::context::with_context(pins.context(), || {
            eos_time::datetime::DateTime::now(&eos_time::tz::TzArg::Local)
                .and_then(|now| now.isoformat(' '))
        })
    };
    if std::env::var_os(CHILD).is_some() {
        assert_eq!(
            std::env::var("TZ").as_deref(),
            Ok("Europe/Berlin"),
            "the child runs under another zone"
        );
        assert_eq!(
            local_now().ok().as_deref(),
            Some("1970-01-01 00:00:00+00:00")
        );
        return;
    }
    let exe = std::env::current_exe().unwrap_or_else(|error| panic!("{error}"));
    let output = std::process::Command::new(exe)
        .args([
            "the_pinned_context_is_utc_whatever_the_host_zone",
            "--exact",
            "--test-threads=1",
        ])
        .env(CHILD, "1")
        .env("TZ", "Europe/Berlin")
        .output()
        .unwrap_or_else(|error| panic!("{error}"));
    let stdout = String::from_utf8_lossy(&output.stdout);
    assert!(
        output.status.success() && stdout.contains("1 passed"),
        "{stdout}{}",
        String::from_utf8_lossy(&output.stderr)
    );
}
