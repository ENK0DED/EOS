//! Replays the golden case of `parity/targets/lifespan.py`: the order of the steps of
//! `lifespan(app)` with stand-ins that note their calls, the jobs registered with their
//! settings and fallbacks, the arguments of the tick loop and its cancellation.
//!
//! The manager is the real one of `eos_http::retention`; its construction, its
//! registrations and the arguments of its run are noted from the constants and the
//! status the lifespan leaves (`SHUTDOWN_TIMEOUT`, `LIFESPAN_JOBS`, `TICK_INTERVAL`,
//! `ACTIVATION_CHECK_INTERVAL`), the cancellation from the manager's log line.

use std::sync::{Arc, Mutex, PoisonError};

use eos_http::lifespan::{
    ACTIVATION_CHECK_INTERVAL, LIFESPAN_JOBS, Lifespan, SHUTDOWN_TIMEOUT, TICK_INTERVAL, shutdown,
    startup,
};
use eos_http::log::{LogRecord, LogSink};
use eos_http::retention::{Condition, JobFn, PyException};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::Value;

/// The Python functions the lifespan registers, in the order of `LIFESPAN_JOBS`.
const FUNCTIONS: [&str; 6] = [
    "supervise_eosdash",
    "autosave_config",
    "cache_clear",
    "save_eos_database",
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

/// Notes the cancellation of the tick loop.
struct Sink(Events);

impl LogSink for Sink {
    fn log(&self, record: LogRecord) {
        if record.message == "RetentionManager: tick loop cancelled, shutting down..." {
            push(&self.0, "run cancelled".to_owned());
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
    let condition_events = events.clone();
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
        jobs: FUNCTIONS.map(|_| JobFn::Sync(Arc::new(|| Ok(())))),
        config_eos_ready: Condition::Sync(Arc::new(move || {
            push(
                &condition_events,
                format!(
                    "run tick_interval={TICK_INTERVAL} activation_check_interval={ACTIVATION_CHECK_INTERVAL}"
                ),
            );
            push(
                &condition_events,
                "activation_condition config_eos_ready True".to_owned(),
            );
            Ok(true)
        })),
        save_eos_state: async_step(&events, failing, "save_eos_state"),
        stop_eosdash: async_step(&events, failing, "stop_eosdash"),
    };
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let sink: Arc<dyn LogSink> = Arc::new(Sink(events.clone()));
    let raised = runtime.block_on(async {
        let started = startup(&lifespan, Arc::new(|| 0.0), sink, None).await?;
        push(
            &events,
            format!("RetentionManager shutdown_timeout={SHUTDOWN_TIMEOUT}"),
        );
        for ((name, attr, fallback), function) in LIFESPAN_JOBS.iter().zip(FUNCTIONS) {
            push(
                &events,
                format!("register {name} {function} {attr} {fallback} None"),
            );
        }
        let registered: Vec<String> = started
            .manager
            .jobs()
            .iter()
            .map(eos_http::retention::Job::name)
            .collect();
        assert_eq!(
            registered,
            LIFESPAN_JOBS.map(|(name, _, _)| name.to_owned())
        );
        push(&events, "serving".to_owned());
        tokio::task::yield_now().await;
        tokio::task::yield_now().await;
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
    let sink: Arc<dyn LogSink> = Arc::new(Sink(calls.clone()));
    runtime
        .block_on(async {
            let started = startup(&lifespan, Arc::new(|| 500.0), sink, None).await?;
            shutdown(started, &lifespan).await
        })
        .unwrap_or_else(|error| panic!("{error:?}"));
    let calls = calls.lock().unwrap_or_else(PoisonError::into_inner).clone();
    assert_eq!(calls, Vec::<String>::new());
}
