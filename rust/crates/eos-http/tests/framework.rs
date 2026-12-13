//! Routing and dispatch of the framework on small applications: the rules of Starlette
//! and FastAPI that the application of EOS hides behind its catch-all routes
//! (`redirect_slashes`, the 404 of the router), panics of handlers, and HEAD.
//!
//! The expected answers are those of Starlette 1.7 and FastAPI 0.162 for the same route
//! shapes (the answers of the full application are in `tests/wire.rs` and the REST cases).

mod common;

use std::sync::Arc;

use eos_http::app::{App, Handler, HandlerResult, Reply};
use eos_http::log::{Level, MemoryLog};
use eos_http::params::{Default, Location, Param, Signature};
use eos_http::parse::{self, Parsed};
use eos_http::request::Request;
use eos_http::response::Response;
use eos_pydantic::schema::Type;
use eos_pydantic::value::Value;

/// A request as the server builds it from raw bytes.
fn request(raw: &[u8]) -> Request {
    let Parsed::Complete(head, _) = parse::parse_head(raw) else {
        panic!("not a complete head: {raw:?}");
    };
    let target = parse::parse_target(&head.target).unwrap_or_else(|| panic!("target"));
    Request::from_head(
        &head,
        &target.path,
        &target.query,
        Some(("127.0.0.1".to_owned(), 8503)),
        Some(("127.0.0.1".to_owned(), 50_000)),
    )
}

fn get(path: &str) -> Request {
    request(format!("GET {path} HTTP/1.1\r\nHost: localhost:8503\r\n\r\n").as_bytes())
}

fn with_method(method: &str, path: &str) -> Request {
    request(format!("{method} {path} HTTP/1.1\r\nHost: localhost:8503\r\n\r\n").as_bytes())
}

fn answer(app: &App, request: Request) -> Response {
    let runtime = tokio::runtime::Builder::new_current_thread()
        .enable_all()
        .build()
        .unwrap_or_else(|error| panic!("{error}"));
    runtime.block_on(app.handle(request))
}

fn text(name: &'static str) -> Handler {
    Handler::asynchronous(move |request: Request| async move {
        let params: Vec<String> = request
            .path_params
            .iter()
            .map(|(key, value)| format!("{key}={value}"))
            .collect();
        Ok(Reply::Content(Value::Str(format!(
            "{name} {}",
            params.join(" ")
        ))))
    })
}

fn app_of(routes: &[(&str, &str, &'static str)]) -> (App, Arc<MemoryLog>) {
    let log = Arc::new(MemoryLog::default());
    let mut app = App::new(log.clone());
    for (method, path, name) in routes {
        app.route(method, path, name, text(name))
            .unwrap_or_else(|error| panic!("{error}"));
    }
    (app, log)
}

fn header(response: &Response, name: &str) -> Option<String> {
    response
        .header(name)
        .map(|value| String::from_utf8_lossy(value).into_owned())
}

#[test]
fn the_first_full_match_wins_and_parameters_are_decoded() {
    let (app, _) = app_of(&[
        ("GET", "/items/{item}", "one"),
        ("GET", "/items/{rest:path}", "rest"),
    ]);
    let response = answer(&app, get("/items/a%20b"));
    assert_eq!(response.status, 200);
    assert_eq!(response.body, br#""one item=a b""#);
    // `[^/]+` does not take a slash, `.*` does; `%2F` is a slash after decoding.
    let response = answer(&app, get("/items/a%2Fb"));
    assert_eq!(response.body, br#""rest rest=a/b""#);
}

#[test]
fn a_partial_match_answers_405_with_the_methods_of_the_first() {
    let (app, _) = app_of(&[
        ("GET", "/x", "get"),
        ("PUT", "/x", "put"),
        ("DELETE", "/{path:path}", "any"),
    ]);
    let response = answer(&app, with_method("POST", "/x"));
    assert_eq!(response.status, 405);
    assert_eq!(header(&response, "allow").as_deref(), Some("GET"));
    assert_eq!(response.body, br#"{"detail":"Method Not Allowed"}"#);
    // An APIRoute for GET does not take HEAD.
    let response = answer(&app, with_method("HEAD", "/x"));
    assert_eq!(response.status, 405);
}

#[test]
fn redirect_slashes_without_catch_all_routes() {
    let (app, _) = app_of(&[("GET", "/a", "a"), ("POST", "/b/", "b")]);
    // A trailing slash added or removed, a match of any kind redirects with 307.
    let response = answer(&app, get("/a/?x=1"));
    assert_eq!(response.status, 307);
    assert_eq!(
        header(&response, "location").as_deref(),
        Some("http://localhost:8503/a?x=1")
    );
    let response = answer(&app, get("/b"));
    assert_eq!(response.status, 307);
    assert_eq!(
        header(&response, "location").as_deref(),
        Some("http://localhost:8503/b/")
    );
    // Every trailing slash is removed (`rstrip("/")`).
    let response = answer(&app, get("/a///"));
    assert_eq!(
        header(&response, "location").as_deref(),
        Some("http://localhost:8503/a")
    );
    // No route at all: the 404 of the router.
    let response = answer(&app, get("/c"));
    assert_eq!(response.status, 404);
    assert_eq!(response.body, br#"{"detail":"Not Found"}"#);
    assert_eq!(
        header(&response, "content-type").as_deref(),
        Some("application/json")
    );
}

#[test]
fn python_re_semantics_of_newlines() {
    let (app, _) = app_of(&[
        ("GET", "/v1/health", "health"),
        ("GET", "/{path:path}", "any"),
    ]);
    // `$` matches before a final newline.
    let response = answer(&app, get("/v1/health%0A"));
    assert_eq!(response.body, br#""health ""#);
    // `.*` does not take a newline: no route matches, also not after redirect_slashes.
    let response = answer(&app, get("/a%0Ab"));
    assert_eq!(response.status, 404);
    assert_eq!(response.body, br#"{"detail":"Not Found"}"#);
    // `re.match("^/(?P<path>.*)$", "/nope\n")`: the group stops before the newline.
    let response = answer(&app, get("/nope%0A"));
    assert_eq!(response.body, br#""any path=nope""#);
}

#[test]
fn a_panic_is_an_unexpected_exception() {
    let log = Arc::new(MemoryLog::default());
    let mut app = App::new(log.clone());
    app.route(
        "GET",
        "/sync",
        "sync",
        Handler::synchronous(|_request| panic!("sync handler broke")),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    app.route(
        "GET",
        "/async",
        "async",
        Handler::asynchronous(|_request| async { panic!("async handler broke") }),
    )
    .unwrap_or_else(|error| panic!("{error}"));
    for (path, message) in [
        ("/sync", "sync handler broke"),
        ("/async", "async handler broke"),
    ] {
        let response = answer(&app, get(path));
        assert_eq!(response.status, 500);
        assert!(response.close, "the connection closes after the 500");
        assert_eq!(
            String::from_utf8_lossy(&response.body),
            format!(
                r#"{{"type":"/problems/internal-server-error","title":"Internal Server Error","status":500,"detail":"An unexpected error occurred.","instance":"{path}"}}"#
            )
        );
        let records = log.take();
        assert!(
            records.iter().any(|record| record.level == Level::Error
                && record
                    .exception
                    .as_ref()
                    .is_some_and(|(_, text)| text == message)),
            "{records:?}"
        );
    }
}

#[test]
fn a_head_of_a_starlette_route_is_its_get() {
    let mut app = App::new(Arc::new(MemoryLog::default()));
    for route in eos_http::docs::routes().unwrap_or_else(|error| panic!("{error}")) {
        app.push(route);
    }
    let response = answer(&app, with_method("HEAD", "/docs"));
    assert_eq!(response.status, 200);
    assert_eq!(header(&response, "content-length").as_deref(), Some("1013"));
    let response = answer(&app, with_method("PATCH", "/docs"));
    assert_eq!(header(&response, "allow").as_deref(), Some("GET, HEAD"));
}

#[test]
fn a_running_handler_survives_the_server() {
    // A panic inside the server process is answered; the next request is served.
    let server = common::Server::start(false);
    let first = server.exchange(
        b"GET /v1/health HTTP/1.1\r\nHost: localhost:8503\r\n\r\n",
        std::time::Duration::from_millis(600),
    );
    assert!(
        first.starts_with(b"HTTP/1.1 500 Internal Server Error\r\n"),
        "{first:?}"
    );
    assert!(first.ends_with(b"<closed>"), "{first:?}");
    let second = server.exchange(
        b"GET /site-map HTTP/1.1\r\nHost: localhost:8503\r\n\r\n",
        std::time::Duration::from_millis(600),
    );
    assert!(
        second.starts_with(b"HTTP/1.1 307 Temporary Redirect\r\n"),
        "{second:?}"
    );
}

#[test]
fn panicking_code_on_the_real_server_is_an_unexpected_exception() {
    // Python raises in each of these places; ServerErrorMiddleware answers the 500
    // problem, `unexpected_exception_handler` logs it, the next request is served.
    let log = Arc::new(MemoryLog::default());
    let mut app = App::new(log.clone());
    let routes: Vec<(&str, Handler)> = vec![
        (
            "/before",
            Handler::asynchronous(|_request: Request| -> std::future::Ready<HandlerResult> {
                panic!("before the future")
            }),
        ),
        (
            "/inside",
            Handler::asynchronous(|_request| async { panic!("inside the future") }),
        ),
        (
            "/sync",
            Handler::synchronous(|_request| panic!("in the sync handler")),
        ),
        (
            "/ok",
            Handler::asynchronous(|_request| async { Ok(Reply::Content(Value::Str("ok".into()))) }),
        ),
    ];
    for (path, handler) in routes {
        app.route("GET", path, path, handler)
            .unwrap_or_else(|error| panic!("{error}"));
    }
    let factory: Arc<dyn Fn() -> Value + Send + Sync> =
        Arc::new(|| panic!("in the default factory"));
    let route = App::api_route(
        "GET",
        "/factory",
        "factory",
        Handler::asynchronous(|_request| async { Ok(Reply::Content(Value::None)) }),
    )
    .unwrap_or_else(|error| panic!("{error}"))
    .with_signature(
        Signature::new("/factory").param(
            Param::new(Location::Query, "q", &Type::Str, Default::Factory(factory))
                .unwrap_or_else(|error| panic!("{error:?}")),
        ),
    );
    app.push(route);
    let server = common::Server::serve(app, Arc::clone(&log));
    for (path, message) in [
        ("/before", "before the future"),
        ("/inside", "inside the future"),
        ("/sync", "in the sync handler"),
        ("/factory", "in the default factory"),
    ] {
        let answer = server.exchange(
            format!("GET {path} HTTP/1.1\r\nHost: localhost:8503\r\n\r\n").as_bytes(),
            std::time::Duration::from_millis(600),
        );
        let text = String::from_utf8_lossy(&answer);
        assert!(
            text.starts_with("HTTP/1.1 500 Internal Server Error\r\n"),
            "{path}: {text:?}"
        );
        assert!(
            text.ends_with(&format!(
                r#"{{"type":"/problems/internal-server-error","title":"Internal Server Error","status":500,"detail":"An unexpected error occurred.","instance":"{path}"}}<closed>"#
            )),
            "{path}: {text:?}"
        );
        let records = log.take();
        assert!(
            records.iter().any(|record| record.level == Level::Error
                && record
                    .exception
                    .as_ref()
                    .is_some_and(|(class, text)| { class == "PanicException" && text == message })),
            "{path}: {records:?}"
        );
        let next = server.exchange(
            b"GET /ok HTTP/1.1\r\nHost: localhost:8503\r\n\r\n",
            std::time::Duration::from_millis(300),
        );
        assert!(next.starts_with(b"HTTP/1.1 200 OK\r\n"), "{path}: {next:?}");
        assert!(next.ends_with(br#""ok""#), "{path}: {next:?}");
    }
}
