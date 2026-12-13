//! The set-up contract of the REST cases (`parity/README.md`, "REST cases") and the
//! test-only control routes (`parity/rest/harness.py`, `_add_control`).
//!
//! The switch is [`SetUp::from_vars`]: with `EOS_PARITY_NOW` set the process is a frozen
//! test server (`EOS_DIR`, `EOS_CONFIG_DIR` and the instant must be valid); without it
//! nothing of this module applies. The control routes come only with
//! `EOS_PARITY_CONTROL=1` as well, in front of every other route:
//! `PUT /__parity/clock` (`async`, body `dict[str, str]`) and `POST /__parity/step`
//! (`async`, no body).

use std::path::PathBuf;
use std::sync::atomic::{AtomicI64, Ordering};
use std::sync::{Arc, Mutex, PoisonError};

use eos_coremodel::pyjson;
use eos_pydantic::schema::Type;
use eos_pydantic::value::{Dict, Value};
use eos_time::context::{Clock, Context, Environ};
use eos_time::datetime::{DateTime, DtClass, Naive};
use eos_time::isoformat::datetime_fromisoformat;
use eos_time::tz;
use eos_time::tzdb::TzSource;

use crate::app::{App, Handler, Reply, Route};
use crate::docs;
use crate::eosredirect::{self, SettingsSource};
use crate::eosroutes::stub_routes;
use crate::log::LogSink;
use crate::params::{Default, Location, Param, Signature};
use crate::problem::Raised;
use crate::retention::RetentionManager;
use crate::router::RouteError;

/// `ENV_NOW`: the frozen wall clock, ISO 8601 with offset.
pub const ENV_NOW: &str = "EOS_PARITY_NOW";
/// `ENV_FIXTURES`: a JSON file with the answers of outgoing HTTP requests.
pub const ENV_FIXTURES: &str = "EOS_PARITY_FIXTURES";
/// `ENV_CONTROL`: `"1"` offers the control routes.
pub const ENV_CONTROL: &str = "EOS_PARITY_CONTROL";
/// `CONTROL_PREFIX`.
pub const CONTROL_PREFIX: &str = "/__parity";
/// `UNSTEPPED_JOBS`: the jobs a step does not run.
pub const UNSTEPPED_JOBS: &[&str] = &["supervise_eosdash"];

/// `instant_us(text)`: microseconds since 1970-01-01 UTC of an ISO 8601 instant with an
/// offset.
///
/// # Errors
///
/// `ValueError` of `datetime.fromisoformat`, or `ValueError: the instant '...' has no
/// offset`, as class and `str()`.
pub fn instant_us(text: &str) -> Result<i64, (String, String)> {
    let failed = |error: eos_time::error::PyError| (error.kind.name().to_owned(), error.message);
    let moment = datetime_fromisoformat(text).map_err(failed)?;
    if moment.tz.is_none() {
        return Err((
            "ValueError".to_owned(),
            format!("the instant {} has no offset", eos_time::pystr::repr(text)),
        ));
    }
    let epoch = DateTime::new(Naive::date(1970, 1, 1), 0, Some(tz::utc()), DtClass::Stdlib);
    let delta = moment.sub_dt(&epoch).map_err(failed)?;
    // `// timedelta(microseconds=1)` is exact; every datetime lies within `i64`.
    i64::try_from(delta.total_microseconds()).map_err(|_| {
        (
            "OverflowError".to_owned(),
            "date value out of range".to_owned(),
        )
    })
}

/// A fixture: the answer to an outgoing HTTP request of the server (`Fixture`).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixture {
    /// HTTP method of the request.
    pub method: String,
    /// URL of the request without query.
    pub url: String,
    /// The answer.
    pub answer: FixtureAnswer,
}

/// What a fixture answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FixtureAnswer {
    /// An HTTP answer: status, headers in their order, body (the UTF-8 text sent as is).
    Http {
        /// Status.
        status: u16,
        /// Headers.
        headers: Vec<(String, String)>,
        /// Body.
        body: Vec<u8>,
    },
    /// `"error"`: the request fails, `"connection"` as without a network.
    Error(String),
}

/// A set-up the process cannot serve with.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetUpError(pub String);

impl std::fmt::Display for SetUpError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str(&self.0)
    }
}

/// The variables of the set-up contract.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SetUp {
    /// `EOS_DIR`: data and output.
    pub eos_dir: PathBuf,
    /// `EOS_CONFIG_DIR`: configuration.
    pub config_dir: PathBuf,
    /// `EOS_PARITY_NOW`, the text.
    pub now: String,
    /// `EOS_PARITY_NOW` as microseconds since 1970-01-01 UTC.
    pub now_us: i64,
    /// `EOS_PARITY_FIXTURES`, read.
    pub fixtures: Vec<Fixture>,
    /// `EOS_PARITY_CONTROL == "1"`.
    pub control: bool,
}

impl SetUp {
    /// The set-up of a process with the variables `var` (`std::env::var` in a binary):
    /// `None` without `EOS_PARITY_NOW` (an ordinary server).
    ///
    /// # Errors
    ///
    /// A missing `EOS_DIR` or `EOS_CONFIG_DIR`, an instant without offset or not ISO
    /// 8601, a fixtures file that cannot be read or is no list of fixtures.
    pub fn from_vars(var: impl Fn(&str) -> Option<String>) -> Result<Option<Self>, SetUpError> {
        let Some(now) = var(ENV_NOW) else {
            return Ok(None);
        };
        let (Some(eos_dir), Some(config_dir)) = (
            var("EOS_DIR").filter(|dir| !dir.is_empty()),
            var("EOS_CONFIG_DIR").filter(|dir| !dir.is_empty()),
        ) else {
            return Err(SetUpError(format!(
                "EOS_DIR, EOS_CONFIG_DIR and {ENV_NOW} must be set"
            )));
        };
        let now_us = instant_us(&now)
            .map_err(|(class, message)| SetUpError(format!("{ENV_NOW}: {class}: {message}")))?;
        let fixtures = match var(ENV_FIXTURES).filter(|path| !path.is_empty()) {
            None => Vec::new(),
            Some(path) => read_fixtures(&path)?,
        };
        Ok(Some(Self {
            eos_dir: PathBuf::from(eos_dir),
            config_dir: PathBuf::from(config_dir),
            now,
            now_us,
            fixtures,
            control: var(ENV_CONTROL).as_deref() == Some("1"),
        }))
    }
}

/// `read_fixtures(path)`: the fixtures file of the set-up contract.
///
/// # Errors
///
/// The file cannot be read, is no JSON or no list of fixtures.
pub fn read_fixtures(path: &str) -> Result<Vec<Fixture>, SetUpError> {
    let failed = |message: &str| SetUpError(format!("{ENV_FIXTURES} {path}: {message}"));
    let text = std::fs::read_to_string(path).map_err(|error| failed(&error.to_string()))?;
    let data = pyjson::loads(&text).map_err(|error| failed(&error.message))?;
    let Value::List(items) = data else {
        return Err(failed("not a list of fixtures"));
    };
    items
        .iter()
        .map(|item| fixture(item).ok_or_else(|| failed("not a list of fixtures")))
        .collect()
}

fn text(dict: &Dict, key: &str) -> Option<String> {
    match dict.get_str(key)? {
        Value::Str(text) => Some(text.clone()),
        _ => None,
    }
}

/// `Fixture.from_json(data)`.
fn fixture(item: &Value) -> Option<Fixture> {
    let Value::Dict(dict) = item else {
        return None;
    };
    let method = text(dict, "method")?;
    let url = text(dict, "url")?;
    if dict.get_str("error").is_some() {
        let error = text(dict, "error")?;
        return Some(Fixture {
            method,
            url,
            answer: FixtureAnswer::Error(error),
        });
    }
    let status = match dict.get_str("status")? {
        Value::Int(number) => u16::try_from(number.as_i64()?).ok()?,
        _ => return None,
    };
    let Value::List(pairs) = dict.get_str("headers")? else {
        return None;
    };
    let headers = pairs
        .iter()
        .map(|pair| match pair {
            Value::List(parts) => match parts.as_slice() {
                [Value::Str(name), Value::Str(value)] => Some((name.clone(), value.clone())),
                _ => None,
            },
            _ => None,
        })
        .collect::<Option<Vec<_>>>()?;
    let body = text(dict, "body")?.into_bytes();
    Some(Fixture {
        method,
        url,
        answer: FixtureAnswer::Http {
            status,
            headers,
            body,
        },
    })
}

/// What the control changes in the pinned process (`CLOCK` and `PINS`): the frozen wall
/// clock and the retention manager of the lifespan, once it is made.
#[derive(Clone)]
pub struct Pins {
    now_us: Arc<AtomicI64>,
    start: Context,
    retention_manager: Arc<Mutex<Option<RetentionManager>>>,
}

impl Pins {
    /// The pins of a process frozen at `now_us`; zone data from the bundled `tzdata`
    /// and `TZ=UTC`, the environment `parity/rest/serve.py` restarts a pinned server
    /// with (`parity/record.py`), whatever the zone of this process.
    #[must_use]
    pub fn new(now_us: i64) -> Self {
        Self {
            now_us: Arc::new(AtomicI64::new(now_us)),
            start: Context::new(TzSource::Bundled, Environ::tz("UTC"), Clock::Frozen(now_us)),
            retention_manager: Arc::new(Mutex::new(None)),
        }
    }

    /// The frozen wall clock, microseconds since 1970-01-01 UTC.
    #[must_use]
    pub fn now_us(&self) -> i64 {
        self.now_us.load(Ordering::SeqCst)
    }

    /// `set_clock(now_us)`.
    pub fn set_clock(&self, now_us: i64) {
        self.now_us.store(now_us, Ordering::SeqCst);
    }

    /// The time context a handler runs in (`eos_time::context::with_context`): the
    /// clock frozen at [`Pins::now_us`], in the process that started at the case
    /// instant (dateutil keeps the year of the start).
    // WAITING (eos-time): a clock the control moves for every thread at once; until
    // then each handler of a pinned server takes this context when it starts.
    #[must_use]
    pub fn context(&self) -> Context {
        let mut context = self.start.clone();
        context.clock = Clock::Frozen(self.now_us());
        context
    }

    /// `PINS.retention_manager = manager`: the lifespan made its retention manager.
    pub fn set_retention_manager(&self, manager: RetentionManager) {
        *self
            .retention_manager
            .lock()
            .unwrap_or_else(PoisonError::into_inner) = Some(manager);
    }

    fn retention_manager(&self) -> Option<RetentionManager> {
        self.retention_manager
            .lock()
            .unwrap_or_else(PoisonError::into_inner)
            .clone()
    }
}

/// The application of the parity binary: the documentation routes, the operations of
/// the reference as stubs, `/site-map` and the catch-all routes, and the control routes
/// in front of all with `control`.
///
/// # Errors
///
/// None in practice: every path is fixed and valid.
pub fn stub_app(
    settings: &SettingsSource,
    control: Option<&Pins>,
    log: Arc<dyn LogSink>,
) -> Result<App, RouteError> {
    let mut app = App::new(log);
    for route in docs::routes()?
        .into_iter()
        .chain(stub_routes()?)
        .chain(eosredirect::routes(settings)?)
    {
        app.push(route);
    }
    if let Some(pins) = control {
        app.insert_front(control_routes(pins)?);
    }
    Ok(app)
}

fn dict_of(value: Type) -> Type {
    Type::Dict(Box::new(Type::Str), Box::new(value))
}

fn model_error(error: &eos_pydantic::value::PyErrorValue) -> RouteError {
    RouteError(format!("{}: {}", error.class, error.message))
}

/// `clock(body)`: moves the frozen clock and answers `{"now": body["now"]}`.
fn clock(pins: &Pins, body: Option<&Value>) -> Result<Reply, Raised> {
    let now = match body {
        Some(Value::Dict(dict)) => dict.get_str("now").cloned(),
        _ => None,
    };
    let Some(now) = now else {
        return Err(Raised::other("KeyError", "'now'"));
    };
    let Value::Str(text) = &now else {
        return Err(Raised::other("TypeError", "the body is no dict[str, str]"));
    };
    let now_us = instant_us(text).map_err(|(class, message)| Raised::other(&class, &message))?;
    pins.set_clock(now_us);
    Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![(
        "now".to_owned(),
        now,
    )]))))
}

/// `step()`: runs each enabled job once, in the order of registration.
async fn step(pins: Pins) -> Result<Reply, Raised> {
    let mut ran = Vec::new();
    if let Some(manager) = pins.retention_manager() {
        for job in manager.jobs() {
            let name = job.name();
            if UNSTEPPED_JOBS.contains(&name.as_str()) || manager.interval(&job).is_none() {
                continue;
            }
            manager
                .run_job(&job)
                .await
                .map_err(|error| Raised::other(&error.class, &error.str()))?;
            ran.push(Value::Str(if job.last_error().is_none() {
                name
            } else {
                format!("{name}: failed")
            }));
        }
    }
    Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(vec![(
        "ran".to_owned(),
        Value::List(ran),
    )]))))
}

/// The control routes in their order, on `pins`.
///
/// # Errors
///
/// None in practice: the paths and annotations are fixed and valid.
pub fn control_routes(pins: &Pins) -> Result<Vec<Route>, RouteError> {
    let clock_path = format!("{CONTROL_PREFIX}/clock");
    let step_path = format!("{CONTROL_PREFIX}/step");
    let clock_pins = pins.clone();
    let step_pins = pins.clone();
    let body = Param::new(
        Location::Query,
        "body",
        &dict_of(Type::Str),
        Default::Required,
    )
    .map_err(|error| model_error(&error))?;
    Ok(vec![
        App::api_route(
            "PUT",
            &clock_path,
            "clock",
            Handler::asynchronous(move |request| {
                let result = clock(&clock_pins, request.arguments.get("body"));
                async move { result }
            }),
        )?
        .with_signature(Signature::new(&clock_path).body(body))
        .with_model(&dict_of(Type::Str))
        .map_err(|error| model_error(&error))?
        .hidden(),
        App::api_route(
            "POST",
            &step_path,
            "step",
            Handler::asynchronous(move |_request| step(step_pins.clone())),
        )?
        .with_model(&dict_of(Type::List(Box::new(Type::Str))))
        .map_err(|error| model_error(&error))?
        .hidden(),
    ])
}

#[cfg(test)]
mod tests {
    use super::*;

    fn vars(pairs: &[(&str, &str)]) -> impl Fn(&str) -> Option<String> {
        let pairs: Vec<(String, String)> = pairs
            .iter()
            .map(|(name, value)| ((*name).to_owned(), (*value).to_owned()))
            .collect();
        move |name| {
            pairs
                .iter()
                .find(|(found, _)| found == name)
                .map(|(_, value)| value.clone())
        }
    }

    #[test]
    fn instants_of_the_set_up() {
        // `instant_us` of `parity/rest/harness.py` for the instant of the cases.
        assert_eq!(
            instant_us("2026-09-16T08:20:30.123456+00:00"),
            Ok(1_789_546_830_123_456)
        );
        assert_eq!(instant_us("1969-12-31T23:59:59.999999+00:00"), Ok(-1));
        assert_eq!(
            instant_us("2026-09-16T08:20:30"),
            Err((
                "ValueError".to_owned(),
                "the instant '2026-09-16T08:20:30' has no offset".to_owned()
            ))
        );
    }

    #[test]
    fn set_up_contract() {
        assert_eq!(SetUp::from_vars(vars(&[("EOS_DIR", "/r")])), Ok(None));
        let missing = SetUp::from_vars(vars(&[(ENV_NOW, "2026-09-16T08:20:30+00:00")]));
        assert_eq!(
            missing,
            Err(SetUpError(
                "EOS_DIR, EOS_CONFIG_DIR and EOS_PARITY_NOW must be set".to_owned()
            ))
        );
        let pinned = SetUp::from_vars(vars(&[
            ("EOS_DIR", "/r"),
            ("EOS_CONFIG_DIR", "/r"),
            (ENV_NOW, "2026-09-16T08:20:30+00:00"),
            (ENV_CONTROL, "1"),
        ]));
        let Ok(Some(set_up)) = pinned else {
            panic!("{pinned:?}");
        };
        assert!(set_up.control && set_up.fixtures.is_empty());
        assert_eq!(set_up.now_us, 1_789_546_830_000_000);
        let other = SetUp::from_vars(vars(&[
            ("EOS_DIR", "/r"),
            ("EOS_CONFIG_DIR", "/r"),
            (ENV_NOW, "2026-09-16T08:20:30+00:00"),
            (ENV_CONTROL, "yes"),
        ]));
        assert!(matches!(other, Ok(Some(SetUp { control: false, .. }))));
    }

    #[test]
    fn fixtures_of_the_set_up() {
        let dir = std::env::temp_dir().join(format!("eos-http-fixtures-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let path = dir.join("fixtures.json");
        let written = std::fs::write(
            &path,
            r#"[{"method": "GET", "url": "https://a.example/x", "status": 404,
                "headers": [["content-type", "text/plain"]], "body": "gone"},
               {"method": "POST", "url": "https://b.example/", "error": "connection"}]"#,
        );
        assert!(written.is_ok());
        let fixtures = read_fixtures(&path.to_string_lossy());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(
            fixtures,
            Ok(vec![
                Fixture {
                    method: "GET".to_owned(),
                    url: "https://a.example/x".to_owned(),
                    answer: FixtureAnswer::Http {
                        status: 404,
                        headers: vec![("content-type".to_owned(), "text/plain".to_owned())],
                        body: b"gone".to_vec(),
                    },
                },
                Fixture {
                    method: "POST".to_owned(),
                    url: "https://b.example/".to_owned(),
                    answer: FixtureAnswer::Error("connection".to_owned()),
                },
            ])
        );
    }
}
