//! `src/akkudoktoreos/server/retentionmanager.py`: the manager of the periodic jobs of
//! the server.
//!
//! The clock (`time.monotonic`), the configuration getter, the sleeps of the tick loop
//! and the log are inputs, so a test steps the manager as the recorder does
//! (`parity/targets/retention.py`). Jobs run as tokio tasks: on the current-thread
//! runtime of the server a spawned job starts when the spawner awaits, as
//! `asyncio.ensure_future` does; a `def` job runs on the blocking pool
//! (`run_in_threadpool`).

use std::future::Future;
use std::pin::Pin;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Duration;

use eos_pydantic::value::{Dict, Int, Value};
use tokio::sync::watch;

use crate::log::{Level, LogRecord, LogSink};

/// A Python exception raised with one `str` argument: its class and the argument.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct PyException {
    /// `type(exc).__name__`.
    pub class: String,
    /// `exc.args[0]`.
    pub arg: String,
}

impl PyException {
    /// `class(arg)`.
    pub fn new(class: &str, arg: &str) -> Self {
        Self {
            class: class.to_owned(),
            arg: arg.to_owned(),
        }
    }

    /// `str(exc)`: the argument, quoted for `KeyError`.
    pub fn str(&self) -> String {
        if self.class == "KeyError" {
            eos_time::pystr::repr(&self.arg)
        } else {
            self.arg.clone()
        }
    }

    /// `repr(exc)`: `class('arg')`.
    pub fn repr(&self) -> String {
        format!("{}({})", self.class, eos_time::pystr::repr(&self.arg))
    }
}

/// A number as Python writes it with `str()`: an `int` or a `float`.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PyNum {
    /// An `int`.
    Int(i64),
    /// A `float`.
    Float(f64),
}

impl PyNum {
    /// The value as seconds.
    #[allow(clippy::cast_precision_loss)]
    pub fn seconds(self) -> f64 {
        match self {
            Self::Int(value) => value as f64,
            Self::Float(value) => value,
        }
    }

    /// The value as a Python value.
    pub fn value(self) -> Value {
        match self {
            Self::Int(value) => Value::from(value),
            Self::Float(value) => Value::Float(value),
        }
    }
}

impl std::fmt::Display for PyNum {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            Self::Int(value) => write!(f, "{value}"),
            Self::Float(value) => f.write_str(&eos_time::pystr::float_repr(*value)),
        }
    }
}

/// The future of an `async def` job or hook.
pub type JobFuture = Pin<Box<dyn Future<Output = Result<(), PyException>> + Send>>;

/// A maintenance function: `async def` or `def`, no arguments.
#[derive(Clone)]
pub enum JobFn {
    /// `async def`: awaited on the event loop.
    Async(Arc<dyn Fn() -> JobFuture + Send + Sync>),
    /// `def`: run in the thread pool.
    Sync(Arc<dyn Fn() -> Result<(), PyException> + Send + Sync>),
}

/// An `on_exception` hook: called with the exception of the job.
#[derive(Clone)]
pub enum HookFn {
    /// `async def`.
    Async(Arc<dyn Fn(PyException) -> JobFuture + Send + Sync>),
    /// `def`, run in the thread pool.
    Sync(Arc<dyn Fn(PyException) -> Result<(), PyException> + Send + Sync>),
}

/// `config_getter(key)`: the value of a setting, or the exception of the getter.
pub type ConfigGetter = Arc<dyn Fn(&str) -> Result<Value, PyException> + Send + Sync>;

/// `time.monotonic()`.
pub type MonotonicClock = Arc<dyn Fn() -> f64 + Send + Sync>;

/// The run of the tick loop was cancelled.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct Cancelled;

/// The future of a sleep of the tick loop.
pub type SleepFuture = Pin<Box<dyn Future<Output = Result<(), Cancelled>> + Send>>;

/// `asyncio.sleep(seconds)` of the tick loop, ended early by cancellation.
pub type Sleeper = Arc<dyn Fn(PyNum) -> SleepFuture + Send + Sync>;

/// The future of an `async` activation condition.
pub type ConditionFuture = Pin<Box<dyn Future<Output = Result<bool, PyException>> + Send>>;

/// `activation_condition`: sync or async, its truth value.
#[derive(Clone)]
pub enum Condition {
    /// A function.
    Sync(Arc<dyn Fn() -> Result<bool, PyException> + Send + Sync>),
    /// An `async def`.
    Async(Arc<dyn Fn() -> ConditionFuture + Send + Sync>),
}

/// How `run` ended.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum RunEnd {
    /// `asyncio.CancelledError` (raised again by the reference).
    Cancelled,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// `JobState`: a registered job and its state.
struct JobState {
    name: String,
    func: JobFn,
    interval_attr: String,
    fallback_interval: PyNum,
    on_exception: Option<HookFn>,
    startup_delay_attr: Option<String>,
    started_at: f64,
    last_run_at: f64,
    last_duration: f64,
    last_error: Option<String>,
    run_count: i64,
    is_running: bool,
}

/// A registered job.
#[derive(Clone)]
pub struct Job {
    state: Arc<Mutex<JobState>>,
}

impl Job {
    /// The name of the job.
    pub fn name(&self) -> String {
        lock(&self.state).name.clone()
    }

    /// `last_error`: `str()` of the exception of the last run, `None` after a success.
    pub fn last_error(&self) -> Option<String> {
        lock(&self.state).last_error.clone()
    }

    /// `interval_attr`: the key of its interval setting.
    pub fn interval_attr(&self) -> String {
        lock(&self.state).interval_attr.clone()
    }

    /// `fallback_interval`.
    pub fn fallback_interval(&self) -> PyNum {
        lock(&self.state).fallback_interval
    }

    /// `startup_delay_attr`: the key of the delay of its first run.
    pub fn startup_delay_attr(&self) -> Option<String> {
        lock(&self.state).startup_delay_attr.clone()
    }

    /// Whether it has an `on_exception` hook.
    pub fn has_hook(&self) -> bool {
        lock(&self.state).on_exception.is_some()
    }
}

/// Python's truth value of a setting.
fn truthy(value: &Value) -> bool {
    match value {
        Value::None => false,
        Value::Bool(flag) => *flag,
        Value::Int(Int::Small(number)) => *number != 0,
        Value::Int(Int::Big(_)) => true,
        Value::Float(number) => *number != 0.0,
        Value::Str(text) => !text.is_empty(),
        Value::Bytes(bytes) => !bytes.is_empty(),
        Value::List(items) | Value::Tuple(items) | Value::Set(items) | Value::FrozenSet(items) => {
            !items.is_empty()
        }
        Value::Dict(dict) => !dict.is_empty(),
        _ => true,
    }
}

/// `float(value)`.
fn py_float(value: &Value) -> Result<f64, PyException> {
    match value {
        Value::Bool(flag) => Ok(if *flag { 1.0 } else { 0.0 }),
        Value::Int(number) => number.to_f64().ok_or_else(overflow),
        Value::Float(number) => Ok(*number),
        Value::Str(text) => eos_time::pystr::float(text)
            .map_err(|error| PyException::new(error.kind.name(), &error.message)),
        other => Err(PyException::new(
            "TypeError",
            &format!(
                "float() argument must be a string or a real number, not '{}'",
                other.type_name()
            ),
        )),
    }
}

fn overflow() -> PyException {
    PyException::new("OverflowError", "int too large to convert to float")
}

/// `round(x, 4)`: correctly rounded to 4 decimals.
fn round4(value: f64) -> f64 {
    format!("{value:.4}").parse().unwrap_or(value)
}

impl JobState {
    /// `interval()`: `None` disables the job.
    fn interval(&self, getter: &ConfigGetter, log: &dyn LogSink) -> Option<PyNum> {
        let warn = |error: &PyException| {
            log.log(LogRecord::loguru(
                Level::Warning,
                &format!(
                    "RetentionManager: config key '{}' failed with {}, using fallback {}s",
                    self.interval_attr,
                    error.repr(),
                    self.fallback_interval
                ),
            ));
        };
        match contained(|| getter(&self.interval_attr)) {
            Err(error) => {
                warn(&error);
                Some(self.fallback_interval)
            }
            Ok(Value::None) => None,
            Ok(value) if !truthy(&value) => Some(self.fallback_interval),
            Ok(value) => match py_float(&value) {
                Ok(seconds) => Some(PyNum::Float(seconds)),
                Err(error) => {
                    warn(&error);
                    Some(self.fallback_interval)
                }
            },
        }
    }

    /// `is_due()`: a job that never ran (`last_run_at` is 0.0) is due at once, or as soon
    /// as its startup delay is over.
    fn is_due(
        &self,
        getter: &ConfigGetter,
        clock: &MonotonicClock,
        log: &dyn LogSink,
    ) -> Result<bool, PyException> {
        let Some(interval) = self.interval(getter, log) else {
            return Ok(false);
        };
        if self.last_run_at == 0.0 {
            return Ok(match self.startup_delay(getter)? {
                Some(delay) => clock() - self.started_at >= delay,
                None => true,
            });
        }
        Ok(clock() - self.last_run_at >= interval.seconds())
    }

    /// `float(config_getter(startup_delay_attr))` of a job that has one.
    fn startup_delay(&self, getter: &ConfigGetter) -> Result<Option<f64>, PyException> {
        self.startup_delay_attr
            .as_deref()
            .map(|key| contained(|| getter(key)).and_then(|value| py_float(&value)))
            .transpose()
    }

    /// `summary()`.
    fn summary(&self, getter: &ConfigGetter, log: &dyn LogSink) -> Value {
        let text = |value: &str| Value::Str(value.to_owned());
        Value::Dict(Dict::from_str_pairs(vec![
            ("name".to_owned(), text(&self.name)),
            ("interval_attr".to_owned(), text(&self.interval_attr)),
            (
                "interval_s".to_owned(),
                self.interval(getter, log).map_or(Value::None, PyNum::value),
            ),
            ("last_run_at".to_owned(), Value::Float(self.last_run_at)),
            (
                "last_duration_s".to_owned(),
                Value::Float(round4(self.last_duration)),
            ),
            (
                "last_error".to_owned(),
                self.last_error.as_deref().map_or(Value::None, text),
            ),
            ("run_count".to_owned(), Value::from(self.run_count)),
            ("is_running".to_owned(), Value::Bool(self.is_running)),
        ]))
    }
}

/// A job task started by a tick.
struct RunningTask {
    name: String,
    done: watch::Receiver<bool>,
}

impl RunningTask {
    fn is_done(&self) -> bool {
        *self.done.borrow() || self.done.has_changed().is_err()
    }
}

/// Why `register` refused a job.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RegisterError {
    /// `ValueError(...)`.
    pub error: PyException,
}

/// `RetentionManager`.
#[derive(Clone)]
pub struct RetentionManager {
    getter: ConfigGetter,
    shutdown_timeout: PyNum,
    jobs: Arc<Mutex<Vec<Job>>>,
    running: Arc<Mutex<Vec<RunningTask>>>,
    clock: MonotonicClock,
    log: Arc<dyn LogSink>,
}

impl RetentionManager {
    /// `RetentionManager(config_getter, shutdown_timeout=...)` with the clock and the log.
    pub fn new(
        getter: ConfigGetter,
        shutdown_timeout: PyNum,
        clock: MonotonicClock,
        log: Arc<dyn LogSink>,
    ) -> Self {
        Self {
            getter,
            shutdown_timeout,
            jobs: Arc::new(Mutex::new(Vec::new())),
            running: Arc::new(Mutex::new(Vec::new())),
            clock,
            log,
        }
    }

    fn info(&self, level: Level, message: &str) {
        self.log.log(LogRecord::loguru(level, message));
    }

    /// `register(name, func, interval_attr=..., fallback_interval=..., on_exception=...,
    /// startup_delay_attr=...)`.
    /// `fallback_interval` is `300.0` in the reference when not given.
    ///
    /// # Errors
    ///
    /// `ValueError` for a name that is registered, or a getter that raises anything but
    /// `KeyError` and `IndexError` for the key.
    pub fn register(
        &self,
        name: &str,
        func: JobFn,
        interval_attr: &str,
        fallback_interval: PyNum,
        on_exception: Option<HookFn>,
        startup_delay_attr: Option<&str>,
    ) -> Result<(), RegisterError> {
        if lock(&self.jobs).iter().any(|job| job.name() == name) {
            return Err(RegisterError {
                error: PyException::new(
                    "ValueError",
                    &format!("RetentionManager: job '{name}' is already registered"),
                ),
            });
        }
        if let Err(error) = contained(|| (self.getter)(interval_attr)) {
            if error.class == "KeyError" || error.class == "IndexError" {
                self.info(
                    Level::Warning,
                    &format!(
                        "RetentionManager: config key '{interval_attr}' not found at \
                         registration of job '{name}', will use fallback {fallback_interval}s"
                    ),
                );
            } else {
                return Err(RegisterError {
                    error: PyException::new(
                        "ValueError",
                        &format!(
                            "RetentionManager: interval_attr '{interval_attr}' for job \
                             '{name}' is not accessible via config_getter: {}",
                            error.str()
                        ),
                    ),
                });
            }
        }
        lock(&self.jobs).push(Job {
            state: Arc::new(Mutex::new(JobState {
                name: name.to_owned(),
                func,
                interval_attr: interval_attr.to_owned(),
                fallback_interval,
                on_exception,
                startup_delay_attr: startup_delay_attr.map(str::to_owned),
                started_at: 0.0,
                last_run_at: 0.0,
                last_duration: 0.0,
                last_error: None,
                run_count: 0,
                is_running: false,
            })),
        });
        self.info(
            Level::Info,
            &format!("RetentionManager: registered job '{name}' (config: {interval_attr})"),
        );
        Ok(())
    }

    /// `shutdown_timeout`.
    pub fn shutdown_timeout(&self) -> PyNum {
        self.shutdown_timeout
    }

    /// `unregister(name)`: no-op for an unknown name.
    pub fn unregister(&self, name: &str) {
        lock(&self.jobs).retain(|job| job.name() != name);
    }

    /// The registered jobs in the order of registration (`manager._jobs.values()`).
    pub fn jobs(&self) -> Vec<Job> {
        lock(&self.jobs).clone()
    }

    /// `job.interval()` of a registered job.
    pub fn interval(&self, job: &Job) -> Option<PyNum> {
        lock(&job.state).interval(&self.getter, self.log.as_ref())
    }

    /// Public timings use the same monotonic clock and intervals as tick.
    /// No exception text or configuration values are exposed.
    pub fn diagnostics(&self) -> serde_json::Value {
        let now = (self.clock)();
        let elapsed = |s: f64| if s > 0.0 { s } else { 0.0 };
        serde_json::Value::Array(self.jobs().into_iter().filter_map(|job|{
            let s=lock(&job.state);
            if s.name=="supervise_eosdash"{return None;}
            let interval=s.interval(&self.getter,self.log.as_ref()).map(PyNum::seconds);
            // A job that never ran waits only for its startup delay.
            let due=if s.run_count>0{interval.map(|d|d+s.last_run_at)}
                else{interval.map(|_|s.started_at+s.startup_delay(&self.getter).ok().flatten().unwrap_or(0.0))};
            Some(serde_json::json!({"name":s.name,"running":s.is_running,"runs":s.run_count,
                "failed":s.last_error.is_some(),"interval_s":interval,"last_duration_s":s.last_duration,
                "last_seen_s":(s.run_count>0).then_some(elapsed(now-s.last_run_at)),
                "due_in_s":due.filter(|_|!s.is_running).map(|at|elapsed(at-now))}))
        }).collect())
    }

    /// `tick()`: start every job that is not running and is due, each as its own task.
    ///
    /// # Errors
    ///
    /// The exception of the getter for a startup delay; no job is started then.
    pub fn tick(&self) -> Result<(), PyException> {
        let mut due = Vec::new();
        for job in self.jobs() {
            let state = lock(&job.state);
            if !state.is_running && state.is_due(&self.getter, &self.clock, self.log.as_ref())? {
                drop(state);
                due.push(job);
            }
        }
        if due.is_empty() {
            return Ok(());
        }
        self.info(
            Level::Debug,
            &format!("RetentionManager: {} job(s) due this tick", due.len()),
        );
        for job in due {
            let (done_sender, done) = watch::channel(false);
            let name = job.name();
            let manager = self.clone();
            tokio::spawn(async move {
                // The result of a hook that raised stays in the task, as in asyncio.
                let _ = manager.run_job(&job).await;
                let _ = done_sender.send(true);
            });
            let mut running = lock(&self.running);
            running.retain(|task| !task.is_done());
            running.push(RunningTask { name, done });
        }
        Ok(())
    }

    /// `_run_job(job)`: run the job, store its outcome, call its hook on failure.
    ///
    /// # Errors
    ///
    /// The exception of a hook that raised (after the state is stored).
    pub async fn run_job(&self, job: &Job) -> Result<(), PyException> {
        let (name, func, hook) = {
            let mut state = lock(&job.state);
            state.is_running = true;
            (
                state.name.clone(),
                state.func.clone(),
                state.on_exception.clone(),
            )
        };
        let start = (self.clock)();
        self.info(
            Level::Debug,
            &format!("RetentionManager: starting job '{name}'"),
        );
        let outcome = match func {
            JobFn::Async(function) => in_task(move || function()).await,
            JobFn::Sync(function) => in_threadpool(move || function()).await,
        };
        let mut hook_error = None;
        match outcome {
            Ok(()) => {
                lock(&job.state).last_error = None;
                self.info(
                    Level::Debug,
                    &format!(
                        "RetentionManager: job '{name}' completed in {:.3}s",
                        (self.clock)() - start
                    ),
                );
            }
            Err(error) => {
                lock(&job.state).last_error = Some(error.str());
                self.log.log(LogRecord::exception_while(
                    &format!(
                        "RetentionManager: job '{name}' raised an exception: {}",
                        error.str()
                    ),
                    &error.class,
                    &error.str(),
                ));
                if let Some(hook) = hook {
                    let result = match hook {
                        HookFn::Async(function) => in_task(move || function(error)).await,
                        HookFn::Sync(function) => in_threadpool(move || function(error)).await,
                    };
                    hook_error = result.err();
                }
            }
        }
        let mut state = lock(&job.state);
        state.last_duration = (self.clock)() - start;
        state.last_run_at = (self.clock)();
        state.run_count += 1;
        state.is_running = false;
        hook_error.map_or(Ok(()), Err)
    }

    /// Wait, without a limit, until every job task started by a tick has ended
    /// (`asyncio.gather(*manager._running_tasks)`).
    pub async fn wait_for_jobs(&self) {
        let mut waiting: Vec<watch::Receiver<bool>> = lock(&self.running)
            .iter()
            .map(|task| task.done.clone())
            .collect();
        for done in &mut waiting {
            let _ = done.wait_for(|finished| *finished).await;
        }
    }

    /// `shutdown()`: wait up to the shutdown timeout for the running job tasks.
    pub async fn shutdown(&self) {
        let tasks: Vec<(String, watch::Receiver<bool>)> = {
            let mut running = lock(&self.running);
            running.retain(|task| !task.is_done());
            running
                .iter()
                .map(|task| (task.name.clone(), task.done.clone()))
                .collect()
        };
        if tasks.is_empty() {
            return;
        }
        self.info(
            Level::Info,
            &format!(
                "RetentionManager: shutdown — waiting up to {}s for {} task(s) to finish",
                self.shutdown_timeout,
                tasks.len()
            ),
        );
        let mut waiting: Vec<watch::Receiver<bool>> =
            tasks.iter().map(|(_, done)| done.clone()).collect();
        let all = async {
            for done in &mut waiting {
                let _ = done.wait_for(|finished| *finished).await;
            }
        };
        let limit = duration_of(self.shutdown_timeout);
        let _ = tokio::time::timeout(limit, all).await;
        let pending: Vec<String> = tasks
            .iter()
            .filter(|(_, done)| !(*done.borrow() || done.has_changed().is_err()))
            .map(|(name, _)| eos_time::pystr::repr(name))
            .collect();
        if pending.is_empty() {
            self.info(
                Level::Info,
                "RetentionManager: all tasks finished, shutdown complete",
            );
        } else {
            self.info(
                Level::Error,
                &format!(
                    "RetentionManager: shutdown timed out after {}s — {} job(s) still running: [{}]",
                    self.shutdown_timeout,
                    pending.len(),
                    pending.join(", ")
                ),
            );
        }
        lock(&self.running).clear();
    }

    /// `run(tick_interval=..., activation_condition=..., activation_check_interval=...)`:
    /// wait for the condition, then tick and sleep until a sleep is cancelled; then
    /// `shutdown()`. A condition that raises is not satisfied and asked again.
    pub async fn run(
        &self,
        tick_interval: PyNum,
        condition: Option<Condition>,
        check_interval: PyNum,
        sleep: &Sleeper,
    ) -> RunEnd {
        if let Some(condition) = condition {
            self.info(
                Level::Info,
                "RetentionManager: waiting for startup condition...",
            );
            loop {
                let answer = match &condition {
                    Condition::Sync(function) => contained(|| function()),
                    Condition::Async(function) => {
                        let function = Arc::clone(function);
                        in_task(move || function()).await
                    }
                };
                match answer {
                    Ok(true) => break,
                    Ok(false) => {}
                    Err(error) => self.log.log(LogRecord::exception_while(
                        &format!(
                            "RetentionManager: startup condition raised exception: {}",
                            error.str()
                        ),
                        &error.class,
                        &error.str(),
                    )),
                }
                if sleep(check_interval).await.is_err() {
                    return RunEnd::Cancelled;
                }
            }
            self.info(Level::Info, "RetentionManager: startup condition satisfied");
        }
        self.info(
            Level::Info,
            &format!("RetentionManager: tick loop started (interval={tick_interval}s)"),
        );
        let started_at = (self.clock)();
        for job in self.jobs() {
            lock(&job.state).started_at = started_at;
        }
        loop {
            if let Err(error) = self.tick() {
                self.log.log(LogRecord::exception_while(
                    &format!(
                        "RetentionManager: unhandled exception in tick: {}",
                        error.str()
                    ),
                    &error.class,
                    &error.str(),
                ));
            }
            if sleep(tick_interval).await.is_err() {
                self.info(
                    Level::Info,
                    "RetentionManager: tick loop cancelled, shutting down...",
                );
                self.shutdown().await;
                return RunEnd::Cancelled;
            }
        }
    }

    /// `status()`: the summary of every job in the order of registration.
    pub fn status(&self) -> Vec<Value> {
        self.jobs()
            .iter()
            .map(|job| lock(&job.state).summary(&self.getter, self.log.as_ref()))
            .collect()
    }
}

/// `run_in_threadpool(function)`: a panic is an exception of the job.
async fn in_threadpool<F>(function: F) -> Result<(), PyException>
where
    F: FnOnce() -> Result<(), PyException> + Send + 'static,
{
    match tokio::task::spawn_blocking(function).await {
        Ok(result) => result,
        Err(error) => Err(panic_exception(error)),
    }
}

/// `await function()` of an `async def` job, hook or condition, in its own task: a panic of the
/// closure or of its future is an exception of the job, and the `finally` of `_run_job`
/// runs.
async fn in_task<F, T>(function: F) -> Result<T, PyException>
where
    F: FnOnce() -> Pin<Box<dyn Future<Output = Result<T, PyException>> + Send>> + Send + 'static,
    T: Send + 'static,
{
    match tokio::spawn(async move { function().await }).await {
        Ok(result) => result,
        Err(error) => Err(panic_exception(error)),
    }
}

/// `function()`, a panic of it the exception `PanicException` (the configuration getter
/// and a synchronous activation condition run on the manager's task).
fn contained<T>(function: impl FnOnce() -> Result<T, PyException>) -> Result<T, PyException> {
    std::panic::catch_unwind(std::panic::AssertUnwindSafe(function)).unwrap_or_else(|payload| {
        Err(PyException::new(
            "PanicException",
            &crate::app::panic_text(payload.as_ref()),
        ))
    })
}

/// The exception `PanicException` of a task that panicked (or was cancelled).
fn panic_exception(error: tokio::task::JoinError) -> PyException {
    let message = if error.is_panic() {
        crate::app::panic_text(error.into_panic().as_ref())
    } else {
        "the job was cancelled".to_owned()
    };
    PyException::new("PanicException", &message)
}

/// Seconds as a duration: none for zero, negative and NaN (asyncio waits no time).
fn duration_of(seconds: PyNum) -> Duration {
    let seconds = seconds.seconds();
    if seconds > 0.0 {
        Duration::try_from_secs_f64(seconds).unwrap_or(Duration::MAX)
    } else {
        Duration::ZERO
    }
}

/// The sleeper of a server: `tokio::time::sleep`, cancelled when `stop` changes.
pub fn tokio_sleeper(stop: watch::Receiver<bool>) -> Sleeper {
    Arc::new(move |seconds: PyNum| {
        let mut stop = stop.clone();
        Box::pin(async move {
            if *stop.borrow() {
                return Err(Cancelled);
            }
            let limit = duration_of(seconds);
            tokio::select! {
                () = tokio::time::sleep(limit) => Ok(()),
                _ = stop.wait_for(|stopped| *stopped) => Err(Cancelled),
            }
        })
    })
}

#[cfg(test)]
mod tests {
    use super::{PyException, PyNum, round4};

    #[test]
    fn python_text_of_numbers_and_exceptions() {
        assert_eq!(PyNum::Float(300.0).to_string(), "300.0");
        assert_eq!(PyNum::Int(10).to_string(), "10");
        assert_eq!(PyNum::Float(0.05).to_string(), "0.05");
        let error = PyException::new("KeyError", "missing");
        assert_eq!(error.str(), "'missing'");
        assert_eq!(error.repr(), "KeyError('missing')");
        let error = PyException::new("ValueError", "could not convert string to float: 'abc'");
        assert_eq!(
            error.repr(),
            "ValueError(\"could not convert string to float: 'abc'\")"
        );
        assert!((round4(2.500_049) - 2.5).abs() < 1e-12);
    }
}
