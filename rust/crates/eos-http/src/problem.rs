//! `src/akkudoktoreos/server/rest/error.py` and the exception classes of the framework.
//!
//! A handler ends with a [`Raised`] where the Python handler raises. The application
//! answers it as the reference does, by the class of the exception (Starlette's
//! `ExceptionMiddleware` looks the handler up along the class's MRO):
//!
//! | Raised | Python class | Handler | Answer |
//! |---|---|---|---|
//! | [`Raised::Starlette`] | `starlette.exceptions.HTTPException` (404 and 405 of the router) | FastAPI's `http_exception_handler` | `{"detail": ...}` as `application/json`, the exception's headers |
//! | [`Raised::Http`] | `fastapi.HTTPException` | `error.http_exception_handler` | problem document, title `HTTP Error`, `str(detail)`; the exception's headers are dropped; logged from status 500 |
//! | [`Raised::Problem`] | `EOSProblem` | `eos_problem_handler` | problem document of its fields |
//! | [`Raised::Validation`] | `RequestValidationError` | `validation_handler` | 422 problem document with [`validation_detail`], not logged |
//! | [`Raised::Other`] | any other exception, a panic | `unexpected_exception_handler` in `ServerErrorMiddleware` | 500 problem document; the connection is closed |

use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_pydantic::value::{Dict, Value};

use crate::log::{LogRecord, LogSink};
use crate::request::Request;
use crate::response::Response;
use crate::status;

/// An exception that is not one of the classes the application handles by name: its
/// class name and `str()`, for the log line and the 500 answer.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Exception {
    /// `type(exc).__name__`.
    pub class: String,
    /// `str(exc)`.
    pub message: String,
    /// `report_id_of(exc)`: the UUID of the report of the failed energy management run.
    pub report_id: Option<String>,
}

impl Exception {
    /// An exception of a class with its message.
    pub fn new(class: &str, message: &str) -> Self {
        Self {
            class: class.to_owned(),
            message: message.to_owned(),
            report_id: None,
        }
    }
}

/// `EOSProblem` (`error.py`): RFC 7807 problem details.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct EosProblem {
    /// `status`.
    pub status: u16,
    /// `title`.
    pub title: String,
    /// `detail`; also `str(problem)`.
    pub detail: String,
    /// `type`, `about:blank` by default.
    pub type_: String,
    /// `cause`: logged with `logger.exception` when set.
    pub cause: Option<Exception>,
    /// `report_id`: the UUID of the report of a failed energy management run.
    pub report_id: Option<String>,
}

impl EosProblem {
    /// `EOSProblem(status=..., title=..., detail=...)` with the default type and no cause.
    pub fn new(status: u16, title: &str, detail: &str) -> Self {
        Self {
            status,
            title: title.to_owned(),
            detail: detail.to_owned(),
            type_: "about:blank".to_owned(),
            cause: None,
            report_id: None,
        }
    }
}

/// `fastapi.HTTPException(status_code, detail, headers)`.
#[derive(Clone, Debug)]
pub struct HttpException {
    /// `status_code`.
    pub status: u16,
    /// `detail`; `None` means the phrase of the status (`HTTPStatus(status).phrase`).
    pub detail: Option<Value>,
    /// `headers`.
    pub headers: Vec<(String, String)>,
}

impl HttpException {
    /// `HTTPException(status_code=status, detail=detail)` with a text detail.
    pub fn new(status: u16, detail: &str) -> Self {
        Self {
            status,
            detail: Some(Value::Str(detail.to_owned())),
            headers: Vec::new(),
        }
    }

    /// `str(exc.detail)`.
    pub fn detail_text(&self) -> String {
        match &self.detail {
            Some(value) => value.str(),
            None => status::phrase(self.status).unwrap_or("").to_owned(),
        }
    }
}

/// `starlette.exceptions.HTTPException`, as the router raises it.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct StarletteHttpException {
    /// `status_code`.
    pub status: u16,
    /// `detail`, the phrase of the status by default.
    pub detail: String,
    /// `headers`.
    pub headers: Vec<(String, String)>,
}

impl StarletteHttpException {
    /// `HTTPException(status_code=status)`: the phrase as detail.
    pub fn new(status: u16) -> Self {
        Self {
            status,
            detail: status::phrase(status).unwrap_or("").to_owned(),
            headers: Vec::new(),
        }
    }
}

/// `fastapi.exceptions.RequestValidationError`: the errors of the request validation.
#[derive(Clone, Debug)]
pub struct RequestValidationError {
    /// The errors, each a dict as FastAPI collects them (`type`, `loc`, `msg`, `input`,
    /// `ctx`, ...).
    pub errors: Vec<Value>,
    /// The endpoint `"<METHOD> <path>"` the request was sent to.
    pub endpoint: String,
}

impl RequestValidationError {
    /// The error of `errors` raised for the endpoint `"<METHOD> <path>"`.
    #[must_use]
    pub fn new(errors: Vec<Value>, endpoint: &str) -> Self {
        Self {
            errors,
            endpoint: endpoint.to_owned(),
        }
    }

    /// `str(exc)` without the file, line and function of the Python handler, which a Rust
    /// handler does not have: FastAPI's form for that case,
    /// `"\n  Endpoint: <METHOD> <path>"`. It holds the input of the request.
    #[must_use]
    pub fn text(&self) -> String {
        let mut text = format!(
            "{} validation error{}:\n",
            self.errors.len(),
            if self.errors.len() == 1 { "" } else { "s" }
        );
        for error in &self.errors {
            text.push_str("  ");
            text.push_str(&error.repr());
            text.push('\n');
        }
        if !self.endpoint.is_empty() {
            text.push_str("\n  Endpoint: ");
            text.push_str(&self.endpoint);
        }
        text.truncate(text.trim_end_matches(char::is_whitespace).len());
        text
    }
}

/// `validation_detail`: `<loc joined with dots>: <msg>` of each error, one per line. The
/// `input` of an error is left out, it may be a credential.
#[must_use]
pub fn validation_detail(errors: &[Value]) -> String {
    let line = |error: &Value| {
        let Value::Dict(error) = error else {
            return String::new();
        };
        let loc = match error.get_str("loc") {
            Some(Value::Tuple(parts) | Value::List(parts)) => {
                parts.iter().map(Value::str).collect::<Vec<_>>().join(".")
            }
            _ => String::new(),
        };
        let msg = error.get_str("msg").map(Value::str).unwrap_or_default();
        format!("{loc}: {msg}")
    };
    errors.iter().map(line).collect::<Vec<_>>().join("\n")
}

/// What a handler raises (boxed: a result of a handler stays small).
#[derive(Clone, Debug)]
pub enum Raised {
    /// `starlette.exceptions.HTTPException`.
    Starlette(Box<StarletteHttpException>),
    /// `fastapi.HTTPException`.
    Http(Box<HttpException>),
    /// `EOSProblem`.
    Problem(Box<EosProblem>),
    /// `RequestValidationError`.
    Validation(Box<RequestValidationError>),
    /// Any other exception.
    Other(Box<Exception>),
}

impl Raised {
    /// Any other exception: its class and `str()`.
    pub fn other(class: &str, message: &str) -> Self {
        Self::Other(Box::new(Exception::new(class, message)))
    }
}

impl From<StarletteHttpException> for Raised {
    fn from(error: StarletteHttpException) -> Self {
        Self::Starlette(Box::new(error))
    }
}

impl From<RequestValidationError> for Raised {
    fn from(error: RequestValidationError) -> Self {
        Self::Validation(Box::new(error))
    }
}

impl From<EosProblem> for Raised {
    fn from(problem: EosProblem) -> Self {
        Self::Problem(Box::new(problem))
    }
}

impl From<HttpException> for Raised {
    fn from(error: HttpException) -> Self {
        Self::Http(Box::new(error))
    }
}

impl From<Exception> for Raised {
    fn from(error: Exception) -> Self {
        Self::Other(Box::new(error))
    }
}

/// `json.dumps(content, ensure_ascii=False, allow_nan=False, indent=None,
/// separators=(",", ":"))` of `JSONResponse.render`.
///
/// # Errors
///
/// What `json.dumps` raises: `ValueError` for a non-finite float, `TypeError` for a value
/// JSON cannot hold.
pub fn render_json(content: &Value) -> Result<Vec<u8>, Exception> {
    let options = DumpsOptions {
        ensure_ascii: false,
        allow_nan: false,
        separators: Some((",".to_owned(), ":".to_owned())),
        ..DumpsOptions::default()
    };
    pyjson::dumps(content, &options)
        .map(String::into_bytes)
        .map_err(|error| Exception::new(error.class, &error.message))
}

/// `_problem_response`: the problem document, keys in the order `type`, `title`,
/// `status`, `detail`, `instance` (the path of `request.url`, without the query), as
/// `application/problem+json`; `logger.exception(cause)` first if there is a cause. A
/// `report_id` is the last key.
#[allow(
    clippy::too_many_arguments,
    reason = "the arguments of the reference's function"
)]
pub fn problem_response(
    request: &Request,
    status: u16,
    title: &str,
    detail: &str,
    type_: &str,
    cause: Option<LogRecord>,
    report_id: Option<&str>,
    log: &dyn LogSink,
) -> Response {
    let mut body = Dict::from_str_pairs(vec![
        ("type".to_owned(), Value::Str(type_.to_owned())),
        ("title".to_owned(), Value::Str(title.to_owned())),
        ("status".to_owned(), Value::from(i64::from(status))),
        ("detail".to_owned(), Value::Str(detail.to_owned())),
        ("instance".to_owned(), Value::Str(request.url_path())),
    ]);
    if let Some(cause) = cause {
        log.log(cause);
    }
    if let Some(report_id) = report_id {
        body.insert(Value::from("report_id"), Value::from(report_id));
    }
    // A dict of str and int values always renders.
    let rendered = render_json(&Value::Dict(body)).unwrap_or_default();
    Response::new(status, rendered, Some("application/problem+json"), &[])
}

/// `is_body_allowed_for_status_code` of FastAPI.
pub fn is_body_allowed(status: u16) -> bool {
    !(status < 200 || status == 204 || status == 205 || status == 304)
}

/// The answer to a raised exception, as the registered handlers give it.
pub fn handle(raised: &Raised, request: &Request, log: &dyn LogSink) -> Response {
    match raised {
        Raised::Starlette(error) => {
            // fastapi.exception_handlers.http_exception_handler
            let headers: Vec<(&str, &str)> = error
                .headers
                .iter()
                .map(|(name, value)| (name.as_str(), value.as_str()))
                .collect();
            if !is_body_allowed(error.status) {
                return Response::new(error.status, Vec::new(), None, &headers);
            }
            let content = Dict::from_str_pairs(vec![(
                "detail".to_owned(),
                Value::Str(error.detail.clone()),
            )]);
            let body = render_json(&Value::Dict(content)).unwrap_or_default();
            Response::json_bytes(error.status, body, &headers)
        }
        Raised::Http(error) => problem_response(
            request,
            error.status,
            "HTTP Error",
            &error.detail_text(),
            "about:blank",
            // A client error is not logged: its answer says all there is.
            (error.status >= 500)
                .then(|| LogRecord::exception("HTTPException", &http_exception_str(error))),
            None,
            log,
        ),
        Raised::Problem(problem) => problem_response(
            request,
            problem.status,
            &problem.title,
            &problem.detail,
            &problem.type_,
            problem.cause.as_ref().map(|cause| {
                LogRecord::exception_while(&cause.message, "EOSProblem", &problem.detail)
            }),
            problem.report_id.as_deref(),
            log,
        ),
        // Not logged, as the errors hold the input of the client.
        Raised::Validation(error) => problem_response(
            request,
            422,
            "Validation Error",
            &validation_detail(&error.errors),
            "/problems/validation",
            None,
            None,
            log,
        ),
        Raised::Other(error) => {
            let mut response = problem_response(
                request,
                500,
                "Internal Server Error",
                "An unexpected error occurred.",
                "/problems/internal-server-error",
                Some(LogRecord::exception(&error.class, &error.message)),
                error.report_id.as_deref(),
                log,
            );
            // ServerErrorMiddleware raises the exception again; uvicorn logs it and,
            // as the answer has started, closes the connection.
            log.log(LogRecord::uvicorn_error(
                "Exception in ASGI application\n",
                &error.class,
                &error.message,
            ));
            response.close = true;
            response
        }
    }
}

/// `str(HTTPException)` of Starlette: `f"{status_code}: {detail}"`.
pub fn http_exception_str(error: &HttpException) -> String {
    format!("{}: {}", error.status, error.detail_text())
}

/// `ERROR_PAGE_TEMPLATE` of `error.py`.
pub const ERROR_PAGE_TEMPLATE: &str = r#"
<!DOCTYPE html>
<html lang="en">
<head>
    <meta charset="UTF-8">
    <meta name="viewport" content="width=device-width, initial-scale=1.0">
    <title>Energy Optimization System (EOS) Error</title>
    <style>
        body {
            font-family: -apple-system, BlinkMacSystemFont, 'Segoe UI', Roboto, Oxygen, Ubuntu, sans-serif;
            background-color: #f5f5f5;
            display: flex;
            justify-content: center;
            align-items: center;
            height: 100vh;
            margin: 0;
            padding: 20px;
            box-sizing: border-box;
        }
        .error-container {
            background: white;
            padding: 2rem;
            border-radius: 8px;
            box-shadow: 0 2px 4px rgba(0, 0, 0, 0.1);
            max-width: 500px;
            width: 100%;
            text-align: center;
        }
        .error-code {
            font-size: 4rem;
            font-weight: bold;
            color: #e53e3e;
            margin: 0;
        }
        .error-title {
            font-size: 1.5rem;
            color: #2d3748;
            margin: 1rem 0;
        }
        .error-message {
            color: #4a5568;
            margin-bottom: 1.5rem;
        }
        .error-details {
            background: #f7fafc;
            padding: 1rem;
            border-radius: 4px;
            margin-bottom: 1.5rem;
            text-align: center;
            font-family: monospace;
            white-space: pre-wrap;
            word-break: break-word;
        }
        .back-button {
            background: #3182ce;
            color: white;
            border: none;
            padding: 0.75rem 1.5rem;
            border-radius: 4px;
            text-decoration: none;
            display: inline-block;
            transition: background-color 0.2s;
        }
        .back-button:hover {
            background: #2c5282;
        }
    </style>
</head>
<body>
    <div class="error-container">
        <h1 class="error-code">STATUS_CODE</h1>
        <h2 class="error-title">ERROR_TITLE</h2>
        <p class="error-message">ERROR_MESSAGE</p>
        <div class="error-details">ERROR_DETAILS</div>
        ERROR_LINK
        <a href="/docs" class="back-button">Back to Home</a>
    </div>
</body>
</html>
"#;

/// `html.escape(text, quote)`: `&`, `<`, `>` and with `quote` also `"` and `'`.
pub fn html_escape(text: &str, quote: bool) -> String {
    let mut out = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '&' => out.push_str("&amp;"),
            '<' => out.push_str("&lt;"),
            '>' => out.push_str("&gt;"),
            '"' if quote => out.push_str("&quot;"),
            '\'' if quote => out.push_str("&#x27;"),
            _ => out.push(c),
        }
    }
    out
}

/// `str.replace(old, new)`: every occurrence, left to right, without overlaps.
fn replace(text: &str, old: &str, new: &str) -> String {
    text.replace(old, new)
}

/// `create_error_page(status_code, error_title, error_message, error_details, link_url,
/// link_label)`. The link goes in first, then status and title as they are, then message
/// and details escaped (`html.escape` with its default `quote=True`).
pub fn create_error_page(
    status_code: &str,
    error_title: &str,
    error_message: &str,
    error_details: &str,
    link_url: Option<&str>,
    link_label: &str,
) -> String {
    let link = match link_url {
        Some(url) if !url.is_empty() => format!(
            "<a href=\"{}\" class=\"back-button\">{}</a>",
            html_escape(url, true),
            html_escape(link_label, true)
        ),
        _ => String::new(),
    };
    let page = replace(ERROR_PAGE_TEMPLATE, "ERROR_LINK", &link);
    let page = replace(&page, "STATUS_CODE", status_code);
    let page = replace(&page, "ERROR_TITLE", error_title);
    let page = replace(&page, "ERROR_MESSAGE", &html_escape(error_message, true));
    replace(&page, "ERROR_DETAILS", &html_escape(error_details, true))
}
