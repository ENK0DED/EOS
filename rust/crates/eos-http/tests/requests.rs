//! Replays the golden cases of `parity/targets/httprequests.py`: FastAPI's reading and
//! validation of query, path and body parameters, with the EOS error handlers, on an
//! application of the same routes.
//!
//! Each answer is compared in full (status, headers, body), and the errors of every
//! `RequestValidationError` with the `repr` the reference recorded: neither the answer nor the
//! log shows them in full, so the signature of the route is solved again for them.

use std::sync::Arc;

use eos_http::app::{App, Handler, HandlerResult, Reply};
use eos_http::log::{LogSink, MemoryLog};
use eos_http::params::{Default, Location, Param, Signature};
use eos_http::problem::Raised;
use eos_http::pyurl;
use eos_http::request::Request;
use eos_http::router::Routed;
use eos_parity::{Case, Error, Report, Value as Golden};
use eos_pydantic::adapter::TypeAdapter;
use eos_pydantic::model::ValidateOptions;
use eos_pydantic::schema::{Config, Extra, Field, Meta, ModelBuilder, Type};
use eos_pydantic::value::{Dict, Value};

/// `Annotated[inner, *meta]`.
fn annotated(inner: Type, meta: Vec<Meta>) -> Type {
    Type::Annotated(Box::new(inner), meta)
}

/// A route of the recorder: method, path, signature, handler, response model
/// `dict[str, Any]` (FastAPI's from the return annotation).
fn route(
    app: &mut App,
    method: &str,
    path: &str,
    signature: Signature,
    sync: bool,
    handler: fn(&Request) -> HandlerResult,
) {
    let handler = if sync {
        Handler::synchronous(move |request| handler(&request))
    } else {
        Handler::asynchronous(move |request| async move { handler(&request) })
    };
    let model = Type::Dict(Box::new(Type::Str), Box::new(Type::Any));
    let route = App::api_route(method, path, path, handler)
        .unwrap_or_else(|error| panic!("{error}"))
        .with_signature(signature)
        .with_model(&model)
        .unwrap_or_else(|error| panic!("{}", error.message));
    app.push(route);
}

/// `{name: arguments[name], ...}` of the handler's return value.
fn echo(request: &Request, names: &[(&str, &str)]) -> HandlerResult {
    let pairs = names
        .iter()
        .map(|(key, name)| {
            (
                (*key).to_owned(),
                request.arguments.get(name).cloned().unwrap_or(Value::None),
            )
        })
        .collect();
    Ok(Reply::Content(Value::Dict(Dict::from_str_pairs(pairs))))
}

fn param(location: Location, name: &str, annotation: &Type, default: Default) -> Param {
    Param::new(location, name, annotation, default)
        .unwrap_or_else(|error| panic!("{}: {}", error.class, error.message))
}

/// The application of the recorder.
fn recorder_app(log: Arc<dyn LogSink>) -> App {
    let entry = ModelBuilder::new("Entry")
        .field("start", Type::Str, Field::required())
        .field(
            "hours",
            annotated(Type::Float, vec![Meta::Gt(Value::from(0_i64))]),
            Field::required(),
        )
        .field(
            "note",
            Type::Optional(Box::new(Type::Str)),
            Field::default(Value::None),
        )
        .build();
    let strict = ModelBuilder::new("StrictEntry")
        .config(Config {
            extra: Extra::Forbid,
            ..Config::default()
        })
        .field("start", Type::Str, Field::required())
        .field("hours", Type::Float, Field::default(Value::Float(1.0)))
        .build();
    let sample = ModelBuilder::new("Sample")
        .field("key", Type::Str, Field::required())
        .field("value", Type::Float, Field::required())
        .build();
    let defaulted = ModelBuilder::new("Defaulted")
        .field("hours", Type::Float, Field::default(Value::Float(1.0)))
        .field(
            "note",
            Type::Optional(Box::new(Type::Str)),
            Field::default(Value::None),
        )
        .build();
    let defaulted_adapter = TypeAdapter::new(&Type::Model(defaulted.clone()));
    let factory: Arc<dyn Fn() -> Value + Send + Sync> = Arc::new(move || {
        defaulted_adapter
            .validate_python(&Value::Dict(Dict::new()), ValidateOptions::default())
            .unwrap_or(Value::None)
    });

    let mut app = App::new(log);
    let query = Location::Query;
    let path = Location::Path;
    let optional = |inner: Type| Type::Optional(Box::new(inner));
    route(
        &mut app,
        "GET",
        "/query/required",
        Signature::new("/query/required").param(param(query, "key", &Type::Str, Default::Required)),
        false,
        |r| echo(r, &[("key", "key")]),
    );
    route(
        &mut app,
        "GET",
        "/query/optional",
        Signature::new("/query/optional").param(param(
            query,
            "value",
            &optional(Type::Str),
            Default::Value(Value::None),
        )),
        false,
        |r| echo(r, &[("value", "value")]),
    );
    route(
        &mut app,
        "GET",
        "/query/flag",
        Signature::new("/query/flag").param(param(
            query,
            "tail",
            &Type::Bool,
            Default::Value(Value::Bool(false)),
        )),
        true,
        |r| echo(r, &[("tail", "tail")]),
    );
    route(
        &mut app,
        "GET",
        "/query/bounded",
        Signature::new("/query/bounded").param(param(
            query,
            "limit",
            &annotated(
                Type::Int,
                vec![
                    Meta::Ge(Value::from(1_i64)),
                    Meta::Le(Value::from(20000_i64)),
                ],
            ),
            Default::Value(Value::from(2000_i64)),
        )),
        true,
        |r| echo(r, &[("limit", "limit")]),
    );
    route(
        &mut app,
        "GET",
        "/query/hour",
        Signature::new("/query/hour").param(param(
            query,
            "hour",
            &annotated(
                optional(Type::Int),
                vec![Meta::Ge(Value::from(0_i64)), Meta::Le(Value::from(23_i64))],
            ),
            Default::Value(Value::None),
        )),
        true,
        |r| echo(r, &[("hour", "hour")]),
    );
    route(
        &mut app,
        "GET",
        "/query/keys",
        Signature::new("/query/keys").param(param(
            query,
            "keys",
            &Type::List(Box::new(Type::Str)),
            Default::Required,
        )),
        false,
        |r| echo(r, &[("keys", "keys")]),
    );
    route(
        &mut app,
        "GET",
        "/query/number",
        Signature::new("/query/number").param(param(
            query,
            "value",
            &Type::Float,
            Default::Required,
        )),
        false,
        |r| echo(r, &[("value", "value")]),
    );
    route(
        &mut app,
        "GET",
        "/query/positive",
        Signature::new("/query/positive").param(param(
            query,
            "interval_seconds",
            &annotated(Type::Int, vec![Meta::Gt(Value::from(0_i64))]),
            Default::Value(Value::from(900_i64)),
        )),
        false,
        |r| echo(r, &[("interval_seconds", "interval_seconds")]),
    );
    route(
        &mut app,
        "GET",
        "/query/unvalidated",
        Signature::new("/query/unvalidated").param(param(
            query,
            "count",
            &Type::Int,
            Default::Value(Value::Str("none".to_owned())),
        )),
        true,
        |r| echo(r, &[("count", "count")]),
    );
    route(
        &mut app,
        "GET",
        "/order/{number}",
        Signature::new("/order/{number}")
            .param(param(
                query,
                "flag",
                &Type::Bool,
                Default::Value(Value::Bool(false)),
            ))
            .param(param(path, "number", &Type::Int, Default::Required)),
        false,
        |r| echo(r, &[("flag", "flag"), ("number", "number")]),
    );
    route(
        &mut app,
        "GET",
        "/path/config/{path:path}",
        Signature::new("/path/config/{path:path}").param(param(
            path,
            "path",
            &Type::Str,
            Default::Required,
        )),
        true,
        |r| echo(r, &[("path", "path")]),
    );
    route(
        &mut app,
        "GET",
        "/path/{kind}/{name}",
        Signature::new("/path/{kind}/{name}")
            .param(param(path, "kind", &Type::Str, Default::Required))
            .param(param(path, "name", &Type::Str, Default::Required)),
        false,
        |r| echo(r, &[("kind", "kind"), ("name", "name")]),
    );
    let body = |name: &str, annotation: &Type, default: Default| {
        param(Location::Query, name, annotation, default)
    };
    route(
        &mut app,
        "PUT",
        "/body/model",
        Signature::new("/body/model").body(body(
            "body",
            &Type::Model(entry.clone()),
            Default::Required,
        )),
        false,
        |r| echo(r, &[("body", "body")]),
    );
    route(
        &mut app,
        "PUT",
        "/body/strict",
        Signature::new("/body/strict").body(body("body", &Type::Model(strict), Default::Required)),
        false,
        |r| echo(r, &[("body", "body")]),
    );
    route(
        &mut app,
        "PUT",
        "/body/any",
        Signature::new("/body/any").body(body("value", &Type::Any, Default::Value(Value::None))),
        true,
        |r| echo(r, &[("value", "value")]),
    );
    route(
        &mut app,
        "PUT",
        "/body/list",
        Signature::new("/body/list").body(body(
            "values",
            &annotated(
                Type::List(Box::new(Type::Model(sample))),
                vec![Meta::MaxLen(3)],
            ),
            Default::Required,
        )),
        false,
        |r| echo(r, &[("values", "values")]),
    );
    route(
        &mut app,
        "POST",
        "/body/default",
        Signature::new("/body/default").body(body(
            "params",
            &Type::Model(defaulted),
            Default::Factory(factory),
        )),
        false,
        |r| echo(r, &[("params", "params")]),
    );
    route(
        &mut app,
        "PUT",
        "/body/dict",
        Signature::new("/body/dict").body(body(
            "document",
            &Type::Dict(Box::new(Type::Str), Box::new(Type::Any)),
            Default::Required,
        )),
        false,
        |r| echo(r, &[("document", "document")]),
    );
    route(
        &mut app,
        "PUT",
        "/mixed/{ident}",
        Signature::new("/mixed/{ident}")
            .param(param(path, "ident", &Type::Str, Default::Required))
            .param(param(
                query,
                "flag",
                &Type::Bool,
                Default::Value(Value::Bool(false)),
            ))
            .body(body("body", &Type::Model(entry), Default::Required)),
        true,
        |r| echo(r, &[("ident", "ident"), ("flag", "flag"), ("body", "body")]),
    );
    let header = Location::Header;
    route(
        &mut app,
        "GET",
        "/header/scalar",
        Signature::new("/header/scalar").param(param(
            header,
            "x_token",
            &Type::Str,
            Default::Required,
        )),
        false,
        |r| echo(r, &[("x_token", "x_token")]),
    );
    route(
        &mut app,
        "GET",
        "/header/list",
        Signature::new("/header/list").param(param(
            header,
            "x_tag",
            &optional(Type::List(Box::new(Type::Str))),
            Default::Value(Value::None),
        )),
        false,
        |r| echo(r, &[("x_tag", "x_tag")]),
    );
    route(
        &mut app,
        "GET",
        "/header/alias",
        Signature::new("/header/alias")
            .param(param(header, "token", &Type::Str, Default::Required).alias("X-Api-Key")),
        true,
        |r| echo(r, &[("token", "token")]),
    );
    route(
        &mut app,
        "GET",
        "/header/mixed/{number}",
        Signature::new("/header/mixed/{number}")
            .param(param(header, "x_count", &Type::Int, Default::Required))
            .param(param(path, "number", &Type::Int, Default::Required))
            .param(param(query, "limit", &Type::Int, Default::Required)),
        false,
        |r| {
            echo(
                r,
                &[
                    ("x_count", "x_count"),
                    ("number", "number"),
                    ("limit", "limit"),
                ],
            )
        },
    );
    app
}

/// The request `answer` of the recorder builds: uvicorn's scope of the target.
fn request_of(method: &str, target: &[u8], headers: &[(Vec<u8>, Vec<u8>)]) -> Request {
    let (path, query) = match target.iter().position(|&byte| byte == b'?') {
        Some(at) => (&target[..at], &target[at + 1..]),
        None => (target, &b""[..]),
    };
    let raw = pyurl::decode_latin1(path);
    let decoded = if raw.contains('%') {
        pyurl::unquote(&raw)
    } else {
        raw
    };
    Request {
        method: method.to_owned(),
        http_version: "1.1".to_owned(),
        scheme: "http".to_owned(),
        path: decoded,
        raw_path: path.to_vec(),
        query_string: query.to_vec(),
        headers: headers
            .iter()
            .map(|(name, value)| (name.to_ascii_lowercase(), value.clone()))
            .collect(),
        server: Some(("127.0.0.1".to_owned(), 8503)),
        client: Some(("127.0.0.1".to_owned(), 50000)),
        ..Request::default()
    }
}

fn bytes(value: &Golden) -> Result<Vec<u8>, Error> {
    match value {
        Golden::Bytes(data) => Ok(data.clone()),
        Golden::Str(text) => Ok(text.as_bytes().to_vec()),
        other => panic!("not bytes: {}", other.describe()),
    }
}

/// The answer as the recorder returns it.
fn answer(
    app: &App,
    log: &MemoryLog,
    runtime: &tokio::runtime::Runtime,
    request: Request,
) -> Golden {
    let errors = match app.resolve(&request) {
        Routed::Route(index, path_params) => {
            let request = Request {
                path_params,
                ..request.clone()
            };
            app.routes()[index]
                .signature
                .as_ref()
                .and_then(|signature| match signature.solve(&request) {
                    Err(Raised::Validation(error)) => Some(error.errors),
                    _ => None,
                })
        }
        _ => None,
    };
    let errors = errors.map_or(Golden::Null, |errors| {
        Golden::List(errors.iter().map(|e| Golden::Str(e.repr())).collect())
    });
    let response = runtime.block_on(app.handle(request));
    assert!(log.take().is_empty(), "a rejected request is not logged");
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
        ("errors", errors),
    ])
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
        let Golden::Str(method) = call.arg("method")? else {
            panic!("method");
        };
        let target = bytes(call.arg("target")?)?;
        let mut headers = Vec::new();
        for pair in call.arg("headers")?.as_list()? {
            let pair = pair.as_list()?;
            headers.push((bytes(&pair[0])?, bytes(&pair[1])?));
        }
        let body = bytes(call.arg("body")?)?;
        let mut request = request_of(method, &target, &headers);
        request.body = body;
        report.add(call.compare_result(answer(&app, &log, &runtime, request)));
    }
    report.finish();
    Ok(())
}

#[test]
fn query_parameters() -> Result<(), Error> {
    replay("http/requests/answer_query")
}

#[test]
fn path_parameters() -> Result<(), Error> {
    replay("http/requests/answer_path")
}

#[test]
fn body_parameters() -> Result<(), Error> {
    replay("http/requests/answer_body")
}

#[test]
fn header_parameters() -> Result<(), Error> {
    replay("http/requests/answer_header")
}
