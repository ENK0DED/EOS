//! Replays the golden cases of `parity/targets/httpresponses.py`: FastAPI's serialization
//! of handler results, the response classes and the handlers of `server/rest/error.py`, on
//! an application of the same routes.
//!
//! Each answer is compared in full (status, headers, body), with the class of an
//! exception raised out of the application and the loguru lines (level, message,
//! exception class). The endpoint context of `str(ResponseValidationError)` differs on
//! purpose (`Endpoint: <METHOD> <path>` against the Python file and line) and is cut off
//! as the recorder cuts it.

use std::sync::Arc;

use eos_http::app::{App, Handler, HandlerResult, Reply};
use eos_http::log::{Level, LogSink, MemoryLog};
use eos_http::problem::{
    self, EosProblem, Exception, HttpException, Raised, StarletteHttpException,
};
use eos_http::pyurl;
use eos_http::request::Request;
use eos_http::response::Response;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::model::ValidateOptions;
use eos_pydantic::schema::{Config, Field, ModelBuilder, ModelClass, Type};
use eos_pydantic::value::{Dict, EnumClass, EnumKind, Int, Value};
use num_bigint::BigInt;

type Make = Arc<dyn Fn() -> HandlerResult + Send + Sync>;

fn str_dict(pairs: Vec<(&str, Value)>) -> Value {
    Value::Dict(Dict::from_str_pairs(
        pairs
            .into_iter()
            .map(|(key, value)| (key.to_owned(), value))
            .collect(),
    ))
}

fn text(value: &str) -> Value {
    Value::Str(value.to_owned())
}

fn int(value: i64) -> Value {
    Value::from(value)
}

fn big() -> Value {
    Value::Int(Int::Big(BigInt::from(2).pow(70)))
}

fn instance(class: &Arc<ModelClass>, data: Value) -> Value {
    TypeAdapter::new(&Type::Model(class.clone()))
        .validate_python(&data, ValidateOptions::default())
        .unwrap_or_else(|error| panic!("{error}"))
}

fn content(value: Value) -> Make {
    Arc::new(move || Ok(Reply::Content(value.clone())))
}

fn response(make: impl Fn() -> Response + Send + Sync + 'static) -> Make {
    Arc::new(move || Ok(Reply::Response(make())))
}

fn raising(make: impl Fn() -> Raised + Send + Sync + 'static) -> Make {
    Arc::new(move || Err(make()))
}

/// The models and the enum of the recorder.
struct Models {
    color: Arc<EnumClass>,
    aliased: Arc<ModelClass>,
    public: Arc<ModelClass>,
    private: Arc<ModelClass>,
}

fn models() -> Models {
    let optional_str = Type::Optional(Box::new(Type::Str));
    let aliased = ModelBuilder::new("Aliased")
        .config(Config {
            populate_by_name: true,
            ..Config::default()
        })
        .field("value", Type::Int, Field::required().alias("Value"))
        .field("note", optional_str, Field::default(Value::None))
        .build();
    let public = ModelBuilder::new("Public")
        .field("a", Type::Int, Field::required())
        .field("b", Type::Str, Field::required().alias("B"))
        .build();
    let private = ModelBuilder::new("Private")
        .subclass_of(&public)
        .field("a", Type::Int, Field::required())
        .field("b", Type::Str, Field::required().alias("B"))
        .field("hidden", Type::Str, Field::default(text("h")))
        .build();
    Models {
        color: EnumClass::new("Color", EnumKind::Plain, vec![("RED", text("red"))]),
        aliased,
        public,
        private,
    }
}

fn json_routes(m: &Models) -> Vec<(&'static str, Make)> {
    let floats = [
        0.1,
        1e16,
        1e-7,
        -0.0,
        1e22,
        1.0,
        2.5e-5,
        123_456_789.123_456_79,
        5e-324,
        f64::MAX,
        100.0,
        1e15,
    ];
    let mut keys = Dict::new();
    keys.insert(int(1), text("int"));
    keys.insert(Value::None, text("none"));
    keys.insert(Value::Float(1.5), text("float"));
    let aliased = |value: i64, note: Value| {
        instance(
            &m.aliased,
            str_dict(vec![("Value", int(value)), ("note", note)]),
        )
    };
    vec![
        (
            "floats",
            content(str_dict(vec![(
                "values",
                Value::List(floats.iter().map(|&f| Value::Float(f)).collect()),
            )])),
        ),
        (
            "ints",
            content(str_dict(vec![
                ("big", big()),
                ("negative", int(-1)),
                ("flag", Value::Bool(true)),
                ("none", Value::None),
            ])),
        ),
        (
            "text",
            content(str_dict(vec![
                ("text", text("ä☀\u{2028}\u{0}\u{1f}\"\\/")),
                ("emoji", text("😀")),
            ])),
        ),
        (
            "containers",
            content(str_dict(vec![
                ("tuple", Value::Tuple(vec![int(1), int(2)])),
                ("set", Value::Set(vec![int(3)])),
                ("frozen", Value::FrozenSet(vec![int(4)])),
                (
                    "nested",
                    Value::List(vec![Value::List(vec![]), str_dict(vec![])]),
                ),
            ])),
        ),
        ("keys", content(Value::Dict(keys))),
        (
            "sa keys",
            content(str_dict(vec![
                ("_sa_instance_state", int(1)),
                ("_sab", int(2)),
                ("ok", int(3)),
            ])),
        ),
        (
            "enum",
            content(str_dict(vec![("color", m.color.member("RED"))])),
        ),
        ("model", content(aliased(1, Value::None))),
        (
            "models nested",
            content(Value::List(vec![
                aliased(1, Value::None),
                str_dict(vec![("x", aliased(2, text("n")))]),
            ])),
        ),
        (
            "bytes",
            content(str_dict(vec![("data", Value::Bytes(b"abc".to_vec()))])),
        ),
        (
            "plain list",
            content(Value::List(vec![int(1), text("a"), Value::None])),
        ),
        ("string", content(text("just text"))),
        ("none", content(Value::None)),
        (
            "nan",
            content(str_dict(vec![("x", Value::Float(f64::NAN))])),
        ),
        (
            "infinity",
            content(str_dict(vec![("x", Value::Float(f64::NEG_INFINITY))])),
        ),
        (
            "bytes not utf-8",
            content(str_dict(vec![("data", Value::Bytes(vec![0xff]))])),
        ),
        (
            "json response",
            response(|| {
                let body = problem::render_json(&str_dict(vec![("a", int(1))]))
                    .unwrap_or_else(|error| panic!("{error:?}"));
                Response::json_bytes(201, body, &[("X-Test", "1")])
            }),
        ),
        (
            "problem json",
            response(|| {
                let body = problem::render_json(&str_dict(vec![("type", text("about:blank"))]))
                    .unwrap_or_else(|error| panic!("{error:?}"));
                Response::new(200, body, Some("application/problem+json"), &[])
            }),
        ),
    ]
}

fn model_routes(m: &Models) -> Vec<(&'static str, Type, Make)> {
    let public = Type::Model(m.public.clone());
    vec![
        (
            "filter dict",
            public.clone(),
            content(str_dict(vec![
                ("a", int(1)),
                ("B", text("x")),
                ("extra", int(2)),
            ])),
        ),
        (
            "filter by name",
            public.clone(),
            content(str_dict(vec![("a", int(1)), ("b", text("x"))])),
        ),
        (
            "subclass",
            public.clone(),
            content(instance(
                &m.private,
                str_dict(vec![("a", int(1)), ("B", text("x"))]),
            )),
        ),
        (
            "invalid",
            public.clone(),
            content(str_dict(vec![("a", text("x")), ("B", text("y"))])),
        ),
        (
            "floats",
            Type::List(Box::new(Type::Float)),
            content(Value::List(vec![
                int(1),
                Value::Float(f64::NAN),
                Value::Float(f64::INFINITY),
                Value::Float(0.1),
                Value::Float(1e16),
                Value::Float(1e-7),
                Value::Float(2.5e-5),
            ])),
        ),
        (
            "dict bare",
            Type::bare_dict(),
            content(str_dict(vec![
                ("x", Value::Float(0.1)),
                ("y", Value::Float(1e16)),
                ("z", Value::Bytes(b"ab".to_vec())),
                ("e", m.color.member("RED")),
            ])),
        ),
        (
            "optional none",
            Type::Optional(Box::new(public)),
            content(Value::None),
        ),
        (
            "list of str",
            Type::List(Box::new(Type::Str)),
            content(Value::Tuple(vec![text("a"), text("b")])),
        ),
        (
            "model instance",
            Type::Model(m.aliased.clone()),
            content(instance(&m.aliased, str_dict(vec![("Value", int(3))]))),
        ),
        (
            "big int",
            Type::Dict(Box::new(Type::Str), Box::new(Type::Int)),
            content(str_dict(vec![("a", big())])),
        ),
    ]
}

fn class_routes() -> Vec<(&'static str, Make)> {
    vec![
        ("plain", response(|| Response::plain(200, "text ä"))),
        ("html", response(|| Response::html(404, "<p>ä</p>"))),
        (
            "empty",
            response(|| Response::new(200, Vec::new(), None, &[])),
        ),
        (
            "pdf",
            response(|| {
                Response::new(
                    200,
                    b"%PDF-1.4".to_vec(),
                    Some("application/pdf"),
                    &[(
                        "Content-Disposition",
                        "inline; filename=\"optimization-genetic.pdf\"",
                    )],
                )
            }),
        ),
        ("redirect", response(|| Response::redirect("/docs", 307))),
        (
            "redirect 303 quoted",
            response(|| Response::redirect("/eosdash/ä b?x=1 2#f", 303)),
        ),
        (
            "redirect absolute",
            response(|| Response::redirect("http://127.0.0.1:8504/eosdash/x", 303)),
        ),
    ]
}

fn raise_routes() -> Vec<(&'static str, Make)> {
    vec![
        (
            "problem",
            raising(|| {
                let mut problem = EosProblem::new(409, "Conflict", "busy");
                "/problems/busy".clone_into(&mut problem.type_);
                problem.into()
            }),
        ),
        (
            "problem with cause",
            raising(|| {
                let mut problem = EosProblem::new(500, "Failed", "x");
                problem.cause = Some(Exception::new("ValueError", "inner"));
                problem.into()
            }),
        ),
        (
            "problem with report",
            raising(|| {
                let mut problem = EosProblem::new(422, "Planning failed", "x");
                problem.report_id = Some("0b9f6c1e-3c0a-4f0e-9a53-8f6f2f1c7d42".to_owned());
                problem.into()
            }),
        ),
        (
            "http",
            raising(|| HttpException::new(404, "Key 'x' is not available.").into()),
        ),
        (
            "http dict detail",
            raising(|| {
                let mut error = HttpException::new(400, "");
                error.detail = Some(str_dict(vec![("a", int(1))]));
                error.into()
            }),
        ),
        (
            "http headers",
            raising(|| {
                let mut error = HttpException::new(401, "no");
                error
                    .headers
                    .push(("WWW-Authenticate".to_owned(), "Basic".to_owned()));
                error.into()
            }),
        ),
        (
            "http no detail",
            raising(|| {
                let mut error = HttpException::new(503, "");
                error.detail = None;
                error.into()
            }),
        ),
        (
            "starlette",
            raising(|| StarletteHttpException::new(418).into()),
        ),
        (
            "value error",
            raising(|| Raised::other("ValueError", "boom")),
        ),
        ("key error", raising(|| Raised::other("KeyError", "'k'"))),
    ]
}

fn handler(make: &Make, sync: bool) -> Handler {
    let make = make.clone();
    if sync {
        Handler::synchronous(move |_request| make())
    } else {
        Handler::asynchronous(move |_request| {
            let make = make.clone();
            async move { make() }
        })
    }
}

fn add(app: &mut App, path: &str, make: &Make, sync: bool, model: Option<&Type>) {
    let mut route = App::api_route("GET", path, path, handler(make, sync))
        .unwrap_or_else(|error| panic!("{error}"));
    if let Some(annotation) = model {
        route = route
            .with_model(annotation)
            .unwrap_or_else(|error| panic!("{}", error.message));
    }
    app.push(route);
}

fn recorder_app(log: Arc<dyn LogSink>) -> App {
    let m = models();
    let mut app = App::new(log);
    for (name, make) in json_routes(&m) {
        add(&mut app, &format!("/json/{name}"), &make, false, None);
    }
    for (name, model, make) in model_routes(&m) {
        add(
            &mut app,
            &format!("/model/{name}"),
            &make,
            false,
            Some(&model),
        );
    }
    for (name, make) in class_routes() {
        add(&mut app, &format!("/class/{name}"), &make, false, None);
    }
    for (name, make) in raise_routes() {
        add(&mut app, &format!("/raise/{name}"), &make, false, None);
        add(&mut app, &format!("/raise-sync/{name}"), &make, true, None);
    }
    app
}

fn request_of(target: &[u8]) -> Request {
    let raw = pyurl::decode_latin1(target);
    Request {
        method: "GET".to_owned(),
        http_version: "1.1".to_owned(),
        scheme: "http".to_owned(),
        path: if raw.contains('%') {
            pyurl::unquote(&raw)
        } else {
            raw
        },
        raw_path: target.to_vec(),
        headers: vec![(b"host".to_vec(), b"localhost:8503".to_vec())],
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

fn answer(app: &App, log: &MemoryLog, runtime: &tokio::runtime::Runtime, target: &[u8]) -> Golden {
    let response = runtime.block_on(app.handle(request_of(target)));
    let mut raised = Golden::Null;
    let mut lines = Vec::new();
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
        lines.push(Golden::List(vec![
            Golden::Str(level_name(record.level).to_owned()),
            Golden::Str(message),
            record
                .exception
                .map_or(Golden::Null, |(class, _)| Golden::Str(class)),
        ]));
    }
    Golden::map([
        ("status", Golden::Int(i64::from(response.status))),
        (
            "headers",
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
        ),
        ("body", Golden::Bytes(response.body)),
        ("raised", raised),
        ("log", Golden::List(lines)),
    ])
}

fn bytes(value: &Golden) -> Vec<u8> {
    match value {
        Golden::Bytes(data) => data.clone(),
        other => panic!("not bytes: {}", other.describe()),
    }
}

fn replay(name: &str) -> Result<(), Error> {
    let log = Arc::new(MemoryLog::default());
    let sink: Arc<dyn LogSink> = log.clone();
    let app = recorder_app(sink);
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    let mut report = Report::new();
    for call in &Case::load(name)?.calls {
        let target = bytes(call.arg("target")?);
        report.add(call.compare_result(answer(&app, &log, &runtime, &target)));
    }
    report.finish();
    Ok(())
}

#[test]
fn content_without_response_model() -> Result<(), Error> {
    replay("http/responses/answer_json")
}

#[test]
fn content_with_response_model() -> Result<(), Error> {
    replay("http/responses/answer_model")
}

#[test]
fn response_classes() -> Result<(), Error> {
    replay("http/responses/answer_classes")
}

#[test]
fn raised_exceptions() -> Result<(), Error> {
    replay("http/responses/answer_raise")
}

#[test]
fn error_page() -> Result<(), Error> {
    let mut report = Report::new();
    for call in &Case::load("http/responses/create_error_page")?.calls {
        let arg = |name: &str| -> Result<Option<String>, Error> {
            Ok(match call.arg(name)? {
                Golden::Str(text) => Some(text.clone()),
                _ => None,
            })
        };
        let page = problem::create_error_page(
            &arg("status_code")?.unwrap_or_default(),
            &arg("error_title")?.unwrap_or_default(),
            &arg("error_message")?.unwrap_or_default(),
            &arg("error_details")?.unwrap_or_default(),
            arg("link_url")?.as_deref(),
            &arg("link_label")?.unwrap_or_default(),
        );
        report.add(call.compare_result(Golden::Str(page)));
    }
    report.finish();
    Ok(())
}
