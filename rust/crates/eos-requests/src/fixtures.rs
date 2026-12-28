//! The fixture transport of the parity contract (`parity/rest/harness.py`,
//! `_pin_network`): a server under test answers its outgoing requests only from the
//! fixtures of `EOS_PARITY_FIXTURES`, never from the network.
//!
//! As the harness does it in place of `HTTPAdapter.send`:
//!
//! - a fixture is found by the upper-cased method and the URL of the request without
//!   query and fragment (`urlunsplit` of `urlsplit` with both empty); of fixtures with the
//!   same method and URL the last one counts;
//! - every request is noted as `METHOD URL` (with the query) in `outgoing`, one without a
//!   fixture also in `unanswered`; it raises `ConnectionError("EOS parity: no network and
//!   no fixture for METHOD URL")`, an `error` fixture `ConnectionError("EOS parity:
//!   fixture fails METHOD URL")`;
//! - an answer has the status of the fixture, the reason `OK` below 400 and `Error`
//!   from 400, the headers as `CaseInsensitiveDict(dict(headers))` makes them, and the
//!   body as the content, not decoded (a `Content-Encoding` is not applied) and without
//!   cookies; redirects are followed by the session as for the network;
//! - the timeout is not looked at, not even validated.

use std::path::Path;
use std::sync::Mutex;

use eos_coremodel::pyjson;
use eos_pydantic::value::Value;
use eos_time::pystr;

use crate::error::{Class, Error, Result};
use crate::headers::Headers;
use crate::prepare::PreparedRequest;
use crate::session::{Body, Reply, Transport};
use crate::url::urlsplit;
use crate::wire::{Pools, Timeout};

/// The variable of the set-up contract that names the fixtures file.
pub const ENV_FIXTURES: &str = "EOS_PARITY_FIXTURES";

/// What a fixture answers.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum FixtureAnswer {
    /// An answer of the server.
    Reply {
        /// The status.
        status: u16,
        /// The headers, in order, as the fixture lists them.
        headers: Vec<(String, String)>,
        /// The body.
        body: Vec<u8>,
    },
    /// The request fails as without a network; the text of `error` is not shown.
    Error(String),
}

/// One answer to an outgoing request (`Fixture` of the harness).
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Fixture {
    /// The method.
    pub method: String,
    /// The URL without query.
    pub url: String,
    /// The answer.
    pub answer: FixtureAnswer,
}

impl Fixture {
    /// The defaults of the harness: 200, `content-type: application/json`, no body.
    #[must_use]
    pub fn reply(method: &str, url: &str, status: u16, body: &[u8]) -> Self {
        Fixture {
            method: method.to_owned(),
            url: url.to_owned(),
            answer: FixtureAnswer::Reply {
                status,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: body.to_vec(),
            },
        }
    }

    /// `Fixture.from_json(data)`.
    fn from_value(data: &Value) -> Result<Self> {
        let Value::Dict(dict) = data else {
            return Err(invalid("a fixture is no JSON object"));
        };
        let field = |name: &str| dict.get(&Value::Str(name.to_owned()));
        let text = |name: &str| match field(name) {
            Some(Value::Str(text)) => Ok(text.clone()),
            Some(_) => Err(invalid(&format!("{name} is no string"))),
            None => Err(invalid(&format!("{name} is missing"))),
        };
        let method = text("method")?;
        let url = text("url")?;
        let answer = match field("error") {
            Some(Value::Str(error)) => FixtureAnswer::Error(error.clone()),
            Some(Value::None) => FixtureAnswer::Reply {
                // `error: null` makes a fixture of the defaults.
                status: 200,
                headers: vec![("content-type".to_owned(), "application/json".to_owned())],
                body: Vec::new(),
            },
            Some(_) => return Err(invalid("error is no string")),
            None => {
                let status = match field("status") {
                    Some(Value::Int(status)) => status
                        .as_i64()
                        .and_then(|s| u16::try_from(s).ok())
                        .ok_or_else(|| invalid("status is not from 0 to 65535"))?,
                    _ => return Err(invalid("status is no int")),
                };
                let Some(Value::List(items)) = field("headers") else {
                    return Err(invalid("headers is no list"));
                };
                let mut headers = Vec::new();
                for item in items {
                    match item {
                        Value::List(pair) => match pair.as_slice() {
                            [Value::Str(name), Value::Str(value)] => {
                                headers.push((name.clone(), value.clone()));
                            }
                            _ => return Err(invalid("a header is no pair of strings")),
                        },
                        _ => return Err(invalid("a header is no pair of strings")),
                    }
                }
                FixtureAnswer::Reply {
                    status,
                    headers,
                    body: text("body")?.into_bytes(),
                }
            }
        };
        Ok(Fixture {
            method,
            url,
            answer,
        })
    }
}

fn invalid(what: &str) -> Error {
    Error::new(
        Class::ValueError,
        format!("EOS parity: invalid fixture: {what}"),
    )
}

/// What the transport noted.
#[derive(Debug, Default)]
struct Noted {
    outgoing: Vec<String>,
    unanswered: Vec<String>,
}

/// The fixture transport.
#[derive(Debug, Default)]
pub struct Fixtures {
    /// By upper-cased method and URL; the last fixture of a key wins.
    table: Vec<((String, String), FixtureAnswer)>,
    noted: Mutex<Noted>,
}

impl Fixtures {
    /// The transport answering from `fixtures`.
    #[must_use]
    pub fn new(fixtures: Vec<Fixture>) -> Self {
        let mut table: Vec<((String, String), FixtureAnswer)> = Vec::new();
        for fixture in fixtures {
            let key = (pystr::upper(&fixture.method), fixture.url);
            match table.iter_mut().find(|(k, _)| *k == key) {
                Some(entry) => entry.1 = fixture.answer,
                None => table.push((key, fixture.answer)),
            }
        }
        Fixtures {
            table,
            noted: Mutex::new(Noted::default()),
        }
    }

    /// The fixtures of a fixtures file: a JSON list of `Fixture.to_json`.
    ///
    /// # Errors
    ///
    /// The `JSONDecodeError` of `json.loads`, or `ValueError` for a fixture of another
    /// form.
    pub fn from_json(text: &str) -> Result<Self> {
        let data = pyjson::loads(text)
            .map_err(|error| Error::new(Class::JsonDecodeError, error.message))?;
        let Value::List(items) = data else {
            return Err(invalid("the fixtures are no JSON list"));
        };
        let fixtures = items
            .iter()
            .map(Fixture::from_value)
            .collect::<Result<Vec<_>>>()?;
        Ok(Self::new(fixtures))
    }

    /// `read_fixtures(path)`: the fixtures file at `path`.
    ///
    /// # Errors
    ///
    /// `OSError` when the file cannot be read as UTF-8, else as [`Fixtures::from_json`].
    pub fn read(path: &Path) -> Result<Self> {
        let text = std::fs::read_to_string(path).map_err(|error| {
            Error::new(
                Class::OsError,
                format!("EOS parity: fixtures {}: {error}", path.display()),
            )
        })?;
        Self::from_json(&text)
    }

    /// The fixtures that `EOS_PARITY_FIXTURES` names; none when it is unset or empty.
    ///
    /// # Errors
    ///
    /// As [`Fixtures::read`].
    pub fn from_env() -> Result<Self> {
        match std::env::var_os(ENV_FIXTURES) {
            Some(path) if !path.is_empty() => Self::read(Path::new(&path)),
            _ => Ok(Self::new(Vec::new())),
        }
    }

    fn noted(&self) -> std::sync::MutexGuard<'_, Noted> {
        self.noted
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner)
    }

    /// Every outgoing request so far, `METHOD URL`, answered or not.
    #[must_use]
    pub fn outgoing(&self) -> Vec<String> {
        self.noted().outgoing.clone()
    }

    /// `PINS.take_outgoing()`: the outgoing requests so far, then forgotten.
    pub fn take_outgoing(&self) -> Vec<String> {
        std::mem::take(&mut self.noted().outgoing)
    }

    /// The outgoing requests that no fixture answered.
    #[must_use]
    pub fn unanswered(&self) -> Vec<String> {
        self.noted().unanswered.clone()
    }
}

/// `url_without_query(url)`: `urlunsplit((scheme, netloc, path, "", ""))` of CPython 3.13.
///
/// # Errors
///
/// The errors of `urlsplit`.
pub fn url_without_query(url: &str) -> Result<String> {
    let parts = urlsplit(url)?;
    let mut out = parts.path;
    if !parts.netloc.is_empty() {
        if !out.is_empty() && !out.starts_with('/') {
            out = format!("/{out}");
        }
        out = format!("//{}{out}", parts.netloc);
    } else if out.starts_with("//")
        || (!parts.scheme.is_empty()
            && crate::url::USES_NETLOC.contains(&parts.scheme.as_str())
            && (out.is_empty() || out.starts_with('/')))
    {
        out = format!("//{out}");
    }
    if !parts.scheme.is_empty() {
        out = format!("{}:{out}", parts.scheme);
    }
    Ok(out)
}

/// `CaseInsensitiveDict(dict(headers))`.
fn fixture_headers(headers: &[(String, String)]) -> Headers {
    let mut exact: Vec<(String, String)> = Vec::new();
    for (name, value) in headers {
        match exact.iter_mut().find(|(n, _)| n == name) {
            Some(entry) => entry.1.clone_from(value),
            None => exact.push((name.clone(), value.clone())),
        }
    }
    Headers::from_pairs(exact)
}

impl Transport for Fixtures {
    fn send(
        &self,
        _pools: &mut Pools,
        request: &PreparedRequest,
        _timeout: &Timeout,
    ) -> Result<Reply> {
        let method = pystr::upper(&request.method);
        let shown = format!("{method} {}", request.url);
        let told = format!("{method} {}", eos_log::address(&request.url));
        self.noted().outgoing.push(shown.clone());
        let key = (method, url_without_query(&request.url)?);
        let Some((_, answer)) = self.table.iter().find(|(k, _)| *k == key) else {
            self.noted().unanswered.push(shown.clone());
            return Err(Error::new(
                Class::ConnectionError,
                format!("EOS parity: no network and no fixture for {shown}"),
            )
            .telling(format!("EOS parity: no network and no fixture for {told}")));
        };
        match answer {
            FixtureAnswer::Error(_) => Err(Error::new(
                Class::ConnectionError,
                format!("EOS parity: fixture fails {shown}"),
            )
            .telling(format!("EOS parity: fixture fails {told}"))),
            FixtureAnswer::Reply {
                status,
                headers,
                body,
            } => Ok(Reply {
                status: *status,
                reason: if *status < 400 { "OK" } else { "Error" }.to_owned(),
                headers: fixture_headers(headers),
                body: Body::content(body.clone()),
            }),
        }
    }
}
