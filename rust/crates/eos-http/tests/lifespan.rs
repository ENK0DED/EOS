//! Replays the golden case of `parity/targets/lifespan.py`: the order of the steps of
//! `lifespan(app)` with stand-ins that note their calls, the jobs registered with their
//! settings and fallbacks, the arguments of the tick loop and its cancellation.
//!
//! The manager is the real one of `eos_http::retention`; what is noted comes from it:
//! its shutdown timeout and registrations (each job run once to see which function it
//! is), the tick interval from its log line, the check interval measured on tokio's
//! paused clock between the calls of the condition, the cancellation from its log line.

use std::sync::{Arc, Mutex, PoisonError};

use eos_http::lifespan::{Lifespan, shutdown, startup};
use eos_http::log::{LogRecord, LogSink};
use eos_http::retention::{Condition, JobFn, PyException};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;

/// The Python functions the lifespan registers, in the order of `LIFESPAN_JOBS`.
const FUNCTIONS: [&str; 7] = [
    "supervise_eosdash",
    "autosave_config",
    "cache_clear",
    "save_measurements",
    "save_predictions",
    "compact_eos_database",
    "ems_manage_energy",
];

type Events = Arc<Mutex<Vec<String>>>;

fn push(events: &Events, event: String) {
    events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .push(event);
}

/// Notes the manager's own lines: the start of the tick loop as the arguments of `run`
/// (its `interval=`, the check interval measured between the calls of the condition)
/// and the condition's answer, and the cancellation of the tick loop.
struct Sink {
    events: Events,
    check_interval: Arc<Mutex<Option<f64>>>,
}

impl LogSink for Sink {
    fn log(&self, record: LogRecord) {
        if let Some(rest) = record
            .message
            .strip_prefix("RetentionManager: tick loop started (interval=")
        {
            let tick = rest.strip_suffix("s)").unwrap_or(rest);
            let check = self
                .check_interval
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .map_or_else(|| "?".to_owned(), |seconds| format!("{seconds:?}"));
            push(
                &self.events,
                format!("run tick_interval={tick} activation_check_interval={check}"),
            );
            push(
                &self.events,
                "activation_condition config_eos_ready True".to_owned(),
            );
        }
        if record.message == "RetentionManager: tick loop cancelled, shutting down..." {
            push(&self.events, "run cancelled".to_owned());
        }
    }
}

fn step(events: &Events, failing: Option<&str>, name: &str, noted: String) -> JobFn {
    let events = events.clone();
    let fails = failing == Some(name);
    JobFn::Sync(Arc::new(move || {
        push(&events, noted.clone());
        if fails {
            Err(PyException::new("RuntimeError", "boom"))
        } else {
            Ok(())
        }
    }))
}

fn async_step(events: &Events, failing: Option<&str>, name: &str) -> JobFn {
    let JobFn::Sync(call) = step(events, failing, name, name.to_owned()) else {
        unreachable!("step is sync");
    };
    JobFn::Async(Arc::new(move || {
        let call = call.clone();
        Box::pin(async move { call() })
    }))
}

fn text(value: &Golden) -> Option<String> {
    match value {
        Golden::Str(text) => Some(text.clone()),
        _ => None,
    }
}

fn run_case(initialized: bool, cache_path: Option<String>, failing: Option<&str>) -> Golden {
    let events: Events = Arc::new(Mutex::new(Vec::new()));
    let cache_folder = match cache_path {
        None => "None".to_owned(),
        Some(path) => format!("{path}/numba"),
    };
    // Each job notes the Python function it stands for; the replay runs every registered
    // job once to see which function the lifespan bound to which name.
    let called: Events = Arc::new(Mutex::new(Vec::new()));
    let jobs = FUNCTIONS.map(|function| {
        let called = called.clone();
        JobFn::Sync(Arc::new(move || {
            push(&called, function.to_owned());
            Ok(())
        }))
    });
    // The condition is false at its first call and true at its second: the time between
    // them (tokio's paused clock) is the check interval `run` was given.
    let calls: Arc<Mutex<Vec<tokio::time::Instant>>> = Arc::new(Mutex::new(Vec::new()));
    let check_interval = Arc::new(Mutex::new(None));
    let (condition_calls, measured) = (calls.clone(), check_interval.clone());
    let lifespan = Lifespan {
        config_initialized: Arc::new(move || initialized),
        setup_config: step(
            &events,
            failing,
            "setup_eos_config",
            "setup_eos_config Config".to_owned(),
        ),
        set_cache_folder: step(
            &events,
            failing,
            "set_cache_folder",
            format!("set_cache_folder {cache_folder}"),
        ),
        singletons_init: step(
            &events,
            failing,
            "singletons_init",
            "singletons_init".to_owned(),
        ),
        load_eos_state: async_step(&events, failing, "load_eos_state"),
        config_getter: Arc::new(|_key: &str| Ok(Value::None)),
        jobs,
        config_eos_ready: Condition::Sync(Arc::new(move || {
            let mut calls = condition_calls
                .lock()
                .unwrap_or_else(PoisonError::into_inner);
            calls.push(tokio::time::Instant::now());
            if let [first, second] = calls.as_slice() {
                *measured.lock().unwrap_or_else(PoisonError::into_inner) =
                    Some((*second - *first).as_secs_f64());
            }
            Ok(calls.len() > 1)
        })),
        save_eos_state: async_step(&events, failing, "save_eos_state"),
        stop_eosdash: async_step(&events, failing, "stop_eosdash"),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .start_paused(true)
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let sink: Arc<dyn LogSink> = Arc::new(Sink {
        events: events.clone(),
        check_interval,
    });
    let raised = runtime.block_on(async {
        let started = startup(&lifespan, Arc::new(|| 0.0), sink, None).await?;
        push(
            &events,
            format!(
                "RetentionManager shutdown_timeout={}",
                started.manager.shutdown_timeout()
            ),
        );
        for job in started.manager.jobs() {
            called
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .clear();
            let _ = started.manager.run_job(&job).await;
            let function = called
                .lock()
                .unwrap_or_else(PoisonError::into_inner)
                .join(" ");
            let hook = if job.has_hook() { "hook" } else { "None" };
            let delay = job
                .startup_delay_attr()
                .unwrap_or_else(|| "None".to_owned());
            push(
                &events,
                format!(
                    "register {} {function} {} {} {hook} {delay}",
                    job.name(),
                    job.interval_attr(),
                    job.fallback_interval()
                ),
            );
        }
        push(&events, "serving".to_owned());
        // The paused clock runs on while this task sleeps: the condition is asked twice,
        // the tick loop starts.
        tokio::time::sleep(std::time::Duration::from_secs(60)).await;
        shutdown(started, &lifespan).await
    });
    let events = events
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .iter()
        .map(|event| Golden::Str(event.clone()))
        .collect();
    Golden::map([
        ("events", Golden::List(events)),
        (
            "raised",
            match raised {
                Ok(()) => Golden::Null,
                Err(error) => Golden::List(vec![
                    Golden::Str(error.class.clone()),
                    Golden::Str(error.str()),
                ]),
            },
        ),
    ])
}

#[test]
fn order_of_the_lifespan() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("http/lifespan/lifespan")?.calls {
        let initialized = matches!(call.arg("initialized")?, Golden::Bool(true));
        let cache_path = text(call.arg("cache_path")?);
        let failing = text(call.arg("failing")?);
        report.add(call.compare_result(run_case(initialized, cache_path, failing.as_deref())));
    }
    report.finish();
    Ok(())
}

#[test]
fn an_immediate_shutdown_starts_no_job() {
    // `retention_manager_task.cancel()` before the task first runs: `manager.run` never
    // starts, neither the condition nor a job is called (0 calls in the reference, with
    // the configuration ready, the clock at 500 and every interval 1).
    let calls: Events = Arc::new(Mutex::new(Vec::new()));
    let counting = |name: &'static str| {
        let calls = calls.clone();
        JobFn::Sync(Arc::new(move || {
            push(&calls, name.to_owned());
            Ok(())
        }))
    };
    let noop = || JobFn::Sync(Arc::new(|| Ok(())));
    let condition_calls = calls.clone();
    let lifespan = Lifespan {
        config_initialized: Arc::new(|| true),
        setup_config: noop(),
        set_cache_folder: noop(),
        singletons_init: noop(),
        load_eos_state: noop(),
        config_getter: Arc::new(|_key: &str| Ok(Value::Float(1.0))),
        jobs: FUNCTIONS.map(counting),
        config_eos_ready: Condition::Sync(Arc::new(move || {
            push(&condition_calls, "config_eos_ready".to_owned());
            Ok(true)
        })),
        save_eos_state: noop(),
        stop_eosdash: noop(),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let sink: Arc<dyn LogSink> = Arc::new(Sink {
        events: calls.clone(),
        check_interval: Arc::new(Mutex::new(None)),
    });
    runtime
        .block_on(async {
            let started = startup(&lifespan, Arc::new(|| 500.0), sink, None).await?;
            shutdown(started, &lifespan).await
        })
        .unwrap_or_else(|error| panic!("{error:?}"));
    let calls = calls.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(calls, Vec::<String>::new());
}
