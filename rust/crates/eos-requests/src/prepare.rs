//! The request `requests` builds before it sends anything: `Session.prepare_request`
//! and `PreparedRequest.prepare` of requests 2.34.2 (`requests/sessions.py`,
//! `requests/models.py`).
//!
//! Supported arguments are those of the call sites (`rust/PORTING.md`, "Outgoing HTTP"):
//! `params`, `headers`, `json`. Not ported: `data`, `files`, `cookies`, `auth`, hooks;
//! the session reads no `.netrc` (the reference adds an `Authorization` header from a
//! `.netrc` of the process for a matching host, `trust_env`).

use base64::Engine as _;
use eos_coremodel::error::PyError;
use eos_coremodel::pyjson::{self, DumpsOptions};
use eos_pydantic::value::Value;

use crate::error::{Class, Error, Result, encode_below};
use crate::headers::{Headers, default_headers};
use crate::url::{self, parse_url, quote_plus, requote_uri, unquote, urlsplit, urlunparse};
use crate::wire::Timeout;

/// A value of `params`: what `str()` makes of it is sent, `None` is left out, a list
/// sends its key once per element (`urlencode(..., doseq=True)`).
#[derive(Clone, Debug, PartialEq)]
pub enum ParamValue {
    /// `None`: the key is not sent.
    None,
    /// A `str`.
    Str(String),
    /// An `int`.
    Int(i64),
    /// A `float`: sent as `str(value)` (`repr`).
    Float(f64),
    /// A `bool`: `True` or `False`.
    Bool(bool),
    /// A `list` or `tuple` of values; a `None` element is left out.
    List(Vec<ParamValue>),
}

impl From<&str> for ParamValue {
    fn from(value: &str) -> Self {
        Self::Str(value.to_owned())
    }
}

impl From<String> for ParamValue {
    fn from(value: String) -> Self {
        Self::Str(value)
    }
}

impl From<i64> for ParamValue {
    fn from(value: i64) -> Self {
        Self::Int(value)
    }
}

impl From<f64> for ParamValue {
    fn from(value: f64) -> Self {
        Self::Float(value)
    }
}

impl ParamValue {
    /// `str(value)` of a scalar.
    fn text(&self) -> Result<Option<String>> {
        Ok(match self {
            Self::None => None,
            Self::Str(text) => Some(text.clone()),
            Self::Int(value) => Some(value.to_string()),
            Self::Float(value) => Some(eos_time::pystr::float_repr(*value)),
            Self::Bool(value) => Some(if *value { "True" } else { "False" }.to_owned()),
            Self::List(_) => {
                return Err(Error::unported(
                    "a list inside a list of params (urlencode of a nested sequence) is not ported",
                ));
            }
        })
    }
}

/// `params=` of a call.
#[derive(Clone, Debug, PartialEq)]
pub enum Params {
    /// A dict or a list of pairs, in its order.
    Pairs(Vec<(String, ParamValue)>),
    /// A str: appended to the query as it is (then requoted with the URL).
    Text(String),
}

impl Params {
    /// The pairs of `items`.
    pub fn pairs<K: Into<String>, V: Into<ParamValue>>(
        items: impl IntoIterator<Item = (K, V)>,
    ) -> Self {
        Self::Pairs(
            items
                .into_iter()
                .map(|(k, v)| (k.into(), v.into()))
                .collect(),
        )
    }

    /// `_encode_params(params)`.
    fn encode(&self) -> Result<String> {
        match self {
            Self::Text(text) => Ok(text.clone()),
            Self::Pairs(pairs) => {
                let mut parts = Vec::new();
                for (key, value) in pairs {
                    let values: Vec<&ParamValue> = match value {
                        ParamValue::List(items) => items.iter().collect(),
                        other => vec![other],
                    };
                    for item in values {
                        if let Some(text) = item.text()? {
                            parts.push(format!("{}={}", quote_plus(key), quote_plus(&text)));
                        }
                    }
                }
                Ok(parts.join("&"))
            }
        }
    }
}

/// A request after `PreparedRequest.prepare`.
#[derive(Clone, Debug, PartialEq)]
pub struct PreparedRequest {
    /// `method`, upper case.
    pub method: String,
    /// `url`, with the parameters and requoted.
    pub url: String,
    /// `headers`: the defaults of the session merged with those of the call, then
    /// `Content-Length`, `Content-Type` and `Authorization` as the body and the URL
    /// need them.
    pub headers: Headers,
    /// `body`: `None` without one.
    pub body: Option<Vec<u8>>,
}

impl PreparedRequest {
    /// `path_url`: the path (`/` if empty) and the query of the URL.
    ///
    /// # Errors
    ///
    /// The errors of `urlsplit`.
    pub fn path_url(&self) -> Result<String> {
        let parts = urlsplit(&self.url)?;
        let mut target = if parts.path.is_empty() {
            "/".to_owned()
        } else {
            parts.path
        };
        if !parts.query.is_empty() {
            target.push('?');
            target.push_str(&parts.query);
        }
        Ok(target)
    }

    /// `repr(prepared)`: `<PreparedRequest [GET]>`.
    #[must_use]
    pub fn repr(&self) -> String {
        format!("<PreparedRequest [{}]>", self.method)
    }
}

/// `str.lstrip()`: Python's white space (`str.isspace`).
fn lstrip(text: &str) -> &str {
    text.trim_start_matches(eos_time::pystr::is_space)
}

/// `PreparedRequest.prepare_url(url, params)`.
fn prepare_url(url: &str, params: Option<&Params>) -> Result<String> {
    let url = lstrip(url);
    // "Don't do any URL preparation for non-HTTP schemes like `mailto`, `data` etc."
    if url.contains(':') && !url.to_lowercase().starts_with("http") {
        return Ok(url.to_owned());
    }
    let parsed = parse_url(url).map_err(|error| match error.class() {
        Class::ValueError => Error::new(Class::InvalidUrl, error.message()),
        _ => error,
    })?;
    let Some(scheme) = parsed.scheme.filter(|s| !s.is_empty()) else {
        return Err(Error::new(
            Class::MissingSchema,
            format!(
                "Invalid URL {}: No scheme supplied. Perhaps you meant https://{url}?",
                eos_time::pystr::repr(url)
            ),
        ));
    };
    let Some(host) = parsed.host.filter(|h| !h.is_empty()) else {
        return Err(Error::new(
            Class::InvalidUrl,
            format!(
                "Invalid URL {}: No host supplied",
                eos_time::pystr::repr(url)
            ),
        ));
    };
    if !host.is_ascii() {
        return Err(Error::unported(
            "the IDNA encoding of a host that is not ASCII (the idna package) is not ported",
        ));
    }
    if host.starts_with('*') || host.starts_with('.') {
        return Err(Error::new(Class::InvalidUrl, "URL has an invalid label."));
    }
    let mut netloc = parsed.auth.unwrap_or_default();
    if !netloc.is_empty() {
        netloc.push('@');
    }
    netloc.push_str(&host);
    if let Some(port) = parsed.port.filter(|&p| p != 0) {
        netloc.push_str(&format!(":{port}"));
    }
    let path = parsed
        .path
        .filter(|p| !p.is_empty())
        .unwrap_or_else(|| "/".to_owned());
    let mut query = parsed.query.unwrap_or_default();
    let encoded = match params {
        Some(params) => params.encode()?,
        None => String::new(),
    };
    if !encoded.is_empty() {
        if query.is_empty() {
            query = encoded;
        } else {
            query = format!("{query}&{encoded}");
        }
    }
    let fragment = parsed.fragment.unwrap_or_default();
    requote_uri(&urlunparse(&scheme, &netloc, &path, &query, &fragment))
}

/// `check_header_validity((name, value))` of requests.
fn check_header_validity(name: &str, value: &str) -> Result<()> {
    let invalid = |kind: &str, part: &str| {
        Error::new(
            Class::InvalidHeader,
            format!(
                "Invalid leading whitespace, reserved character(s), or return character(s) in header {kind}: {}",
                eos_time::pystr::repr(part)
            ),
        )
        .telling(format!(
            "Invalid leading whitespace, reserved character(s), or return character(s) in the {kind} of a header"
        ))
    };
    // `^[^:\s][^:\r\n]*\Z`.
    let mut chars = name.chars();
    let valid_name = chars
        .next()
        .is_some_and(|c| c != ':' && !eos_time::pystr::is_space(c))
        && chars.all(|c| !matches!(c, ':' | '\r' | '\n'));
    if !valid_name {
        return Err(invalid("name", name));
    }
    // `^\S[^\r\n]*\Z|^\Z`.
    let mut chars = value.chars();
    let valid_value = match chars.next() {
        None => true,
        Some(c) => !eos_time::pystr::is_space(c) && chars.all(|c| !matches!(c, '\r' | '\n')),
    };
    if !valid_value {
        return Err(invalid("value", value));
    }
    Ok(())
}

/// `HTTPBasicAuth` from the user information of the URL (`prepare_auth` with
/// `get_auth_from_url`).
fn basic_auth_from_url(url: &str) -> Result<Option<String>> {
    let parts = urlsplit(url)?;
    let (Some(username), Some(password)) = (parts.username(), parts.password()) else {
        return Ok(None);
    };
    let (username, password) = (unquote(username), unquote(password));
    if username.is_empty() && password.is_empty() {
        return Ok(None);
    }
    let mut joined = encode_below("latin-1", &username, 256)?;
    joined.push(b':');
    joined.extend(encode_below("latin-1", &password, 256)?);
    Ok(Some(format!(
        "Basic {}",
        base64::engine::general_purpose::STANDARD.encode(joined)
    )))
}

/// The `json.dumps(json, allow_nan=False)` of `prepare_body`, as UTF-8 bytes.
fn json_body(json: &Value) -> Result<Vec<u8>> {
    let options = DumpsOptions {
        allow_nan: false,
        ..DumpsOptions::default()
    };
    pyjson::dumps(json, &options)
        .map(String::into_bytes)
        .map_err(|error: PyError| match error.class {
            // `except ValueError as ve: raise InvalidJSONError(ve, request=self)`.
            "ValueError" => Error::new(Class::InvalidJsonError, error.message),
            "TypeError" => Error::new(Class::TypeError, error.message),
            "RecursionError" => Error::new(Class::RecursionError, error.message),
            "MemoryError" => Error::new(Class::MemoryError, error.message),
            other => Error::unported(format!("{other}: {}", error.message)),
        })
}

/// What a call passes to `requests.request` besides method and URL.
#[derive(Clone, Debug, Default)]
pub struct Arguments {
    /// `params=`.
    pub params: Option<Params>,
    /// `headers=`: in order; a value `None` removes a default header of the session.
    pub headers: Option<Vec<(String, Option<String>)>>,
    /// `json=`: `None` and `Some(Value::None)` send no body.
    pub json: Option<Value>,
    /// `timeout=`: no timeout by default.
    pub timeout: Timeout,
    /// `allow_redirects=`: `None` follows redirects (the default of `requests.request`,
    /// `get` and `post`).
    pub allow_redirects: Option<bool>,
}

/// `Session().prepare_request(Request(method, url, headers, json=json, params=params))`:
/// the request a call of `requests.request` sends first.
///
/// # Errors
///
/// `MissingSchema`, `InvalidURL` and `InvalidHeader` with the texts of requests and
/// urllib3, `InvalidJSONError` (NaN or infinity in `json`), the `TypeError` of an
/// object `json.dumps` cannot write, `UnicodeEncodeError` of user information beyond
/// Latin-1, `Unported` for what the port refuses (see the module documentation).
pub fn prepare_request(method: &str, url: &str, arguments: &Arguments) -> Result<PreparedRequest> {
    let method = eos_time::pystr::upper(method);
    let url = prepare_url(url, arguments.params.as_ref())?;
    // `merge_setting(request.headers, session.headers, CaseInsensitiveDict)`.
    let mut merged: Vec<(String, Option<String>)> = default_headers()
        .items()
        .iter()
        .map(|(n, v)| (n.clone(), Some(v.clone())))
        .collect();
    for (name, value) in arguments.headers.iter().flatten() {
        let key = eos_time::pystr::lower(name);
        match merged
            .iter()
            .position(|(other, _)| eos_time::pystr::lower(other) == key)
        {
            Some(index) => merged[index] = (name.clone(), value.clone()),
            None => merged.push((name.clone(), value.clone())),
        }
    }
    let mut headers = Headers::new();
    for (name, value) in merged {
        if let Some(value) = value {
            check_header_validity(&name, &value)?;
            headers.set(name, value);
        }
    }
    // `prepare_body(data={}, files=[], json)`.
    let body = match arguments
        .json
        .as_ref()
        .filter(|j| !matches!(j, Value::None))
    {
        Some(json) => Some(json_body(json)?),
        None => None,
    };
    match &body {
        Some(bytes) => {
            if !bytes.is_empty() {
                headers.set("Content-Length".to_owned(), bytes.len().to_string());
            }
            if !headers.contains("content-type") {
                headers.set("Content-Type".to_owned(), "application/json".to_owned());
            }
        }
        None => {
            if method != "GET" && method != "HEAD" && headers.get("Content-Length").is_none() {
                headers.set("Content-Length".to_owned(), "0".to_owned());
            }
        }
    }
    if let Some(authorization) = basic_auth_from_url(&url)? {
        headers.set("Authorization".to_owned(), authorization);
    }
    Ok(PreparedRequest {
        method,
        url,
        headers,
        body,
    })
}

/// `Session.get_adapter(url)`: the URL must start with `https://` or `http://`, in any
/// case.
///
/// # Errors
///
/// `InvalidSchema: No connection adapters were found for '<url>'`.
pub fn check_adapter(url: &str) -> Result<()> {
    let lower = url.to_lowercase();
    if lower.starts_with("https://") || lower.starts_with("http://") {
        return Ok(());
    }
    Err(Error::new(
        Class::InvalidSchema,
        format!(
            "No connection adapters were found for {}",
            eos_time::pystr::repr(url)
        ),
    ))
}

/// The scheme of a prepared URL (`urlparse(url).scheme`).
///
/// # Errors
///
/// The errors of `urlsplit`.
pub fn scheme_of(url: &str) -> Result<String> {
    Ok(url::urlsplit(url)?.scheme)
}
