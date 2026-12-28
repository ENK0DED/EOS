//! Replays the golden case of `parity/targets/retention.py`: the retention manager driven
//! through the same steps, with the same fake clock, configuration, jobs and sleeps.

use std::sync::{Arc, Mutex, PoisonError};

use eos_http::log::{Level, LogSink, MemoryLog};
use eos_http::retention::{
    Cancelled, Condition, ConfigGetter, HookFn, JobFn, MonotonicClock, PyException, PyNum,
    RetentionManager, RunEnd, Sleeper,
};
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::value::{Int, Value};
use tokio::sync::watch;

type Shared<T> = Arc<Mutex<T>>;

fn get<T: Clone>(shared: &Shared<T>) -> T {
    shared
        .lock()
        .unwrap_or_else(PoisonError::into_inner)
        .clone()
}

fn update<T>(shared: &Shared<T>, change: impl FnOnce(&mut T)) {
    change(&mut shared.lock().unwrap_or_else(PoisonError::into_inner));
}

fn text(value: &Golden) -> String {
    match value {
        Golden::Str(text) => text.clone(),
        other => panic!("not a str: {}", other.describe()),
    }
}

fn number(value: &Golden) -> PyNum {
    match value {
        Golden::Int(number) => PyNum::Int(*number),
        Golden::Float(number) => PyNum::Float(*number),
        other => panic!("not a number: {}", other.describe()),
    }
}

fn config_value(value: &Golden) -> Value {
    match value {
        Golden::Null => Value::None,
        Golden::Bool(flag) => Value::Bool(*flag),
        Golden::Int(number) => Value::from(*number),
        Golden::Float(number) => Value::Float(*number),
        Golden::Str(text) => Value::Str(text.clone()),
        other => panic!("unexpected setting {}", other.describe()),
    }
}

fn golden(value: &Value) -> Golden {
    match value {
        Value::None => Golden::Null,
        Value::Bool(flag) => Golden::Bool(*flag),
        Value::Int(Int::Small(number)) => Golden::Int(*number),
        Value::Float(number) => Golden::Float(*number),
        Value::Str(text) => Golden::Str(text.clone()),
        Value::List(items) => Golden::List(items.iter().map(golden).collect()),
        Value::Dict(dict) => {
            Golden::map(dict.iter().map(|(key, value)| (key.str(), golden(value))))
        }
        other => panic!("unexpected value {}", other.repr()),
    }
}

fn outcome(result: Result<(), PyException>) -> Golden {
    match result {
        Ok(()) => Golden::list([Golden::Str("ok".to_owned())]),
        Err(error) => raised(&error),
    }
}

fn raised(error: &PyException) -> Golden {
    Golden::list([
        Golden::Str("raised".to_owned()),
        Golden::Str(error.class.clone()),
        Golden::Str(error.str()),
    ])
}

/// The state of one scenario.
struct World {
    clock: Shared<f64>,
    config: Shared<Vec<(String, Value)>>,
    events: Shared<Vec<String>>,
    release: watch::Sender<bool>,
}

impl World {
    fn job(&self, name: &str, kind: &str) -> JobFn {
        let events = self.events.clone();
        let note = format!("run {name}");
        match kind {
            "ok" => JobFn::Sync(Arc::new(move || {
                // In the recording the coroutines started in the same tick end first.
                std::thread::sleep(std::time::Duration::from_millis(20));
                update(&events, |list| list.push(note.clone()));
                Ok(())
            })),
            "async-ok" => JobFn::Async(Arc::new(move || {
                let events = events.clone();
                let note = note.clone();
                Box::pin(async move {
                    update(&events, |list| list.push(note));
                    Ok(())
                })
            })),
            "fail" => JobFn::Sync(Arc::new(move || {
                update(&events, |list| list.push(note.clone()));
                Err(PyException::new("ValueError", "job failed"))
            })),
            "async-fail" => JobFn::Async(Arc::new(move || {
                let events = events.clone();
                let note = note.clone();
                Box::pin(async move {
                    update(&events, |list| list.push(note));
                    Err(PyException::new("RuntimeError", "async failed"))
                })
            })),
            "slow" => {
                let clock = self.clock.clone();
                JobFn::Sync(Arc::new(move || {
                    update(&events, |list| list.push(note.clone()));
                    update(&clock, |now| *now += 2.5);
                    Ok(())
                }))
            }
            "block" => {
                let release = self.release.subscribe();
                let name = name.to_owned();
                JobFn::Async(Arc::new(move || {
                    let events = events.clone();
                    let mut release = release.clone();
                    let name = name.clone();
                    Box::pin(async move {
                        update(&events, |list| list.push(format!("start {name}")));
                        let _ = release.wait_for(|released| *released).await;
                        update(&events, |list| list.push(format!("end {name}")));
                        Ok(())
                    })
                }))
            }
            other => panic!("unknown job kind {other}"),
        }
    }

    fn hook(&self, name: &str, kind: &Golden) -> Option<HookFn> {
        let events = self.events.clone();
        let name = name.to_owned();
        match kind {
            Golden::Null => None,
            Golden::Str(kind) if kind == "hook" => Some(HookFn::Sync(Arc::new(move |error| {
                update(&events, |list| {
                    list.push(format!("hook {name} {}", error.repr()));
                });
                Ok(())
            }))),
            Golden::Str(kind) if kind == "async-hook" => {
                Some(HookFn::Async(Arc::new(move |error| {
                    let events = events.clone();
                    let note = format!("hook {name} {}", error.repr());
                    Box::pin(async move {
                        update(&events, |list| list.push(note));
                        Ok(())
                    })
                })))
            }
            Golden::Str(kind) if kind == "hook-fail" => Some(HookFn::Sync(Arc::new(|_error| {
                Err(PyException::new("KeyError", "hook"))
            }))),
            other => panic!("unknown hook {}", other.describe()),
        }
    }
}

async fn settle(manager: &RetentionManager) {
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
    manager.wait_for_jobs().await;
    for _ in 0..5 {
        tokio::task::yield_now().await;
    }
}

async fn scenario(shutdown_timeout: PyNum, steps: &[Golden], log: Arc<MemoryLog>) -> Golden {
    let (release, _) = watch::channel(false);
    let world = World {
        clock: Arc::new(Mutex::new(0.0)),
        config: Arc::new(Mutex::new(Vec::new())),
        events: Arc::new(Mutex::new(Vec::new())),
        release,
    };
    let config = world.config.clone();
    let getter: ConfigGetter = Arc::new(move |key: &str| {
        let value = get(&config)
            .into_iter()
            .find(|(found, _)| found == key)
            .map(|(_, value)| value);
        match value {
            None => Err(PyException::new("KeyError", key)),
            Some(Value::Str(text)) if text == "<KeyError>" => {
                Err(PyException::new("KeyError", key))
            }
            Some(Value::Str(text)) if text == "<IndexError>" => {
                Err(PyException::new("IndexError", key))
            }
            Some(Value::Str(text)) if text == "<RuntimeError>" => {
                Err(PyException::new("RuntimeError", "broken getter"))
            }
            Some(value) => Ok(value),
        }
    });
    let clock_state = world.clock.clone();
    let clock: MonotonicClock = Arc::new(move || get(&clock_state));
    let sink: Arc<dyn LogSink> = log;
    let manager = RetentionManager::new(getter, shutdown_timeout, clock, sink);
    let mut results = Vec::new();
    for step in steps {
        let step = step.as_list().unwrap_or_else(|error| panic!("{error:?}"));
        let op = text(&step[0]);
        let result = match op.as_str() {
            "config" => {
                let key = text(&step[1]);
                let value = config_value(&step[2]);
                update(&world.config, |config| {
                    config.retain(|(found, _)| *found != key);
                    config.push((key, value));
                });
                Golden::Null
            }
            "time" => {
                let now = number(&step[1]).seconds();
                update(&world.clock, |clock| *clock = now);
                Golden::Null
            }
            "register" => {
                let name = text(&step[1]);
                let fallback = match &step[4] {
                    Golden::Null => PyNum::Float(300.0),
                    other => number(other),
                };
                let registered = manager.register(
                    &name,
                    world.job(&name, &text(&step[2])),
                    &text(&step[3]),
                    fallback,
                    world.hook(&name, &step[5]),
                    step.get(6).map(text).as_deref(),
                );
                outcome(registered.map_err(|error| error.error))
            }
            "unregister" => {
                manager.unregister(&text(&step[1]));
                Golden::Null
            }
            "tick" => {
                manager
                    .tick()
                    .unwrap_or_else(|error| panic!("{}", error.str()));
                settle(&manager).await;
                Golden::Null
            }
            "tick-nowait" => {
                manager
                    .tick()
                    .unwrap_or_else(|error| panic!("{}", error.str()));
                for _ in 0..5 {
                    tokio::task::yield_now().await;
                }
                Golden::Null
            }
            "release" => {
                let _ = world.release.send(true);
                settle(&manager).await;
                Golden::Null
            }
            "status" => Golden::List(manager.status().iter().map(golden).collect()),
            "run_job" => {
                let name = text(&step[1]);
                let job = manager
                    .jobs()
                    .into_iter()
                    .find(|job| job.name() == name)
                    .unwrap_or_else(|| panic!("no job {name}"));
                outcome(manager.run_job(&job).await)
            }
            "shutdown" => {
                manager.shutdown().await;
                Golden::Null
            }
            "run" => {
                let result = run_loop(&manager, &world, step).await;
                settle(&manager).await;
                result
            }
            other => panic!("unknown step {other}"),
        };
        results.push(result);
    }
    let _ = world.release.send(true);
    settle(&manager).await;
    Golden::map([
        (
            "events",
            Golden::List(get(&world.events).into_iter().map(Golden::Str).collect()),
        ),
        ("results", Golden::List(results)),
    ])
}

async fn run_loop(manager: &RetentionManager, world: &World, step: &[Golden]) -> Golden {
    let tick_interval = number(&step[1]);
    let check_interval = number(&step[3]);
    let sleeps = usize::try_from(match &step[4] {
        Golden::Int(count) => *count,
        other => panic!("sleeps {}", other.describe()),
    })
    .unwrap_or(0);
    let count = Arc::new(Mutex::new(0_usize));
    let events = world.events.clone();
    let clock = world.clock.clone();
    let sleeper: Sleeper = Arc::new(move |delay: PyNum| {
        let events = events.clone();
        let count = count.clone();
        let clock = clock.clone();
        Box::pin(async move {
            update(&events, |list| list.push(format!("sleep {delay}")));
            update(&clock, |now| *now += delay.seconds());
            update(&count, |count| *count += 1);
            tokio::task::yield_now().await;
            tokio::task::yield_now().await;
            if get(&count) >= sleeps {
                Err(Cancelled)
            } else {
                Ok(())
            }
        })
    });
    let condition = match &step[2] {
        Golden::Null => None,
        Golden::List(answers) => {
            let answers = Arc::new(Mutex::new(answers.clone()));
            Some(Condition::Sync(Arc::new(move || {
                let mut answer = Golden::Null;
                update(&answers, |list| answer = list.remove(0));
                match answer {
                    Golden::Str(text) if text == "raise" => {
                        Err(PyException::new("RuntimeError", "not ready"))
                    }
                    Golden::Bool(flag) => Ok(flag),
                    other => panic!("answer {}", other.describe()),
                }
            })))
        }
        other => panic!("activation {}", other.describe()),
    };
    let RunEnd::Cancelled = manager
        .run(tick_interval, condition, check_interval, &sleeper)
        .await;
    Golden::list([Golden::Str("cancelled".to_owned())])
}

fn level_name(level: Level) -> &'static str {
    match level {
        Level::Debug => "DEBUG",
        Level::Info => "INFO",
        Level::Warning => "WARNING",
        Level::Error => "ERROR",
    }
}

#[test]
fn retention_manager_scenarios() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("http/retention/scenario")?.calls {
        let shutdown_timeout = number(call.arg("shutdown_timeout")?);
        let steps = call.arg("steps")?.as_list()?.to_vec();
        let log = Arc::new(MemoryLog::default());
        let runtime = tokio::runtime::Builder::new_current_thread()
            .enable_all()
            .build()
            .unwrap_or_else(|error| panic!("{error}"));
        let outcome = runtime.block_on(scenario(shutdown_timeout, &steps, log.clone()));
        let lines = log
            .take()
            .into_iter()
            .map(|record| {
                Golden::list([
                    Golden::Str(level_name(record.level).to_owned()),
                    Golden::Str(record.message),
                    record
                        .exception
                        .map_or(Golden::Null, |(class, _)| Golden::Str(class)),
                ])
            })
            .collect();
        let Golden::Map(outcome) = outcome else {
            panic!("outcome");
        };
        let mut result = vec![("log".to_owned(), Golden::List(lines))];
        result.extend(
            outcome
                .iter()
                .map(|(key, value)| (key.clone(), value.clone())),
        );
        report.add(call.compare_result(Golden::map(result)));
    }
    report.finish();
    Ok(())
}

#[test]
fn panicking_jobs_and_hooks_run_the_finally_of_run_job() {
    // `_run_job` stores the outcome in its `finally` whatever the job or its hook raise;
    // a panic is the exception `PanicException`, and the next due tick runs the job again.
    let clock: Shared<f64> = Arc::new(Mutex::new(0.0));
    let now = clock.clone();
    let monotonic: MonotonicClock = Arc::new(move || get(&now));
    let getter: ConfigGetter = Arc::new(|_key: &str| Ok(Value::Float(5.0)));
    let log = Arc::new(MemoryLog::default());
    let sink: Arc<dyn LogSink> = log.clone();
    let manager = RetentionManager::new(getter, PyNum::Float(1.0), monotonic, sink);
    let failing = |message: &'static str| {
        JobFn::Sync(Arc::new(move || {
            Err(PyException::new("ValueError", message))
        }))
    };
    let jobs: Vec<(&str, JobFn, Option<HookFn>)> = vec![
        (
            "async job",
            JobFn::Async(Arc::new(|| Box::pin(async { panic!("async job broke") }))),
            None,
        ),
        (
            "async job closure",
            JobFn::Async(Arc::new(|| panic!("closure broke"))),
            None,
        ),
        (
            "sync job",
            JobFn::Sync(Arc::new(|| panic!("sync job broke"))),
            None,
        ),
        (
            "async hook",
            failing("first"),
            Some(HookFn::Async(Arc::new(|_error| {
                Box::pin(async { panic!("async hook broke") })
            }))),
        ),
        (
            "async hook closure",
            failing("second"),
            Some(HookFn::Async(Arc::new(|_error| {
                panic!("hook closure broke")
            }))),
        ),
        (
            "sync hook",
            failing("third"),
            Some(HookFn::Sync(Arc::new(|_error| panic!("sync hook broke")))),
        ),
    ];
    for (name, func, hook) in jobs {
        manager
            .register(name, func, "interval", PyNum::Float(5.0), hook, None)
            .unwrap_or_else(|error| panic!("{error:?}"));
    }
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let expected_errors = [
        "async job broke",
        "closure broke",
        "sync job broke",
        "first",
        "second",
        "third",
    ];
    for (tick, at) in [(1, 10.0), (2, 20.0)] {
        update(&clock, |now| *now = at);
        runtime.block_on(async {
            manager
                .tick()
                .unwrap_or_else(|error| panic!("{}", error.str()));
            settle(&manager).await;
        });
        let status: Vec<String> = manager.status().iter().map(Value::repr).collect();
        for (summary, error) in status.iter().zip(expected_errors) {
            assert!(
                summary.contains(&format!("'last_error': '{error}'"))
                    && summary.contains(&format!("'run_count': {tick}"))
                    && summary.contains("'is_running': False")
                    && summary.contains(&format!("'last_run_at': {at:.1}")),
                "tick {tick}: {summary}"
            );
        }
    }
    let records = log.take();
    for error in &expected_errors[..3] {
        assert!(
            records.iter().any(|record| record
                .exception
                .as_ref()
                .is_some_and(|(class, text)| class == "PanicException" && text == error)),
            "{error}: {records:?}"
        );
    }
}

#[test]
fn a_panicking_getter_or_condition_is_an_exception() {
    // The getter and the activation condition run on the manager's task; Python's
    // exception handling of `register`, `interval()` and `run` applies to their panics.
    let broken: Shared<bool> = Arc::new(Mutex::new(true));
    let flag = broken.clone();
    let getter: ConfigGetter = Arc::new(move |_key: &str| {
        assert!(!get(&flag), "getter broke");
        Ok(Value::Float(5.0))
    });
    let monotonic: MonotonicClock = Arc::new(|| 10.0);
    let log = Arc::new(MemoryLog::default());
    let sink: Arc<dyn LogSink> = log.clone();
    let manager = RetentionManager::new(getter, PyNum::Float(1.0), monotonic, sink);
    let error = manager
        .register(
            "job",
            JobFn::Sync(Arc::new(|| Ok(()))),
            "interval",
            PyNum::Float(7.0),
            None,
            None,
        )
        .err()
        .map(|error| error.error.repr());
    assert_eq!(
        error.as_deref(),
        Some(
            "ValueError(\"RetentionManager: interval_attr 'interval' for job 'job' is not \
             accessible via config_getter: getter broke\")"
        )
    );
    update(&broken, |flag| *flag = false);
    manager
        .register(
            "job",
            JobFn::Sync(Arc::new(|| Ok(()))),
            "interval",
            PyNum::Float(7.0),
            None,
            None,
        )
        .unwrap_or_else(|error| panic!("{error:?}"));
    update(&broken, |flag| *flag = true);
    let jobs = manager.jobs();
    let interval = jobs.first().and_then(|job| manager.interval(job));
    assert_eq!(
        interval.map(|number| number.to_string()).as_deref(),
        Some("7.0")
    );
    let records = log.take();
    assert!(
        records.iter().any(|record| record.message
            == "RetentionManager: config key 'interval' failed with \
                PanicException('getter broke'), using fallback 7.0s"),
        "{records:?}"
    );
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let never: Sleeper = Arc::new(|_seconds| Box::pin(async { Err(Cancelled) }));
    let conditions = [
        Condition::Sync(Arc::new(|| panic!("sync condition broke"))),
        Condition::Async(Arc::new(|| panic!("condition closure broke"))),
        Condition::Async(Arc::new(|| {
            Box::pin(async { panic!("async condition broke") })
        })),
    ];
    for (condition, text) in conditions.into_iter().zip([
        "sync condition broke",
        "condition closure broke",
        "async condition broke",
    ]) {
        let end = runtime.block_on(manager.run(
            PyNum::Float(1.0),
            Some(condition),
            PyNum::Float(1.0),
            &never,
        ));
        assert_eq!(end, RunEnd::Cancelled, "{text}");
        let records = log.take();
        assert!(
            records.iter().any(|record| record.message
                == format!("RetentionManager: startup condition raised exception: {text}")
                && record
                    .exception
                    .as_ref()
                    .is_some_and(|(class, _)| class == "PanicException")),
            "{text}: {records:?}"
        );
    }
}
