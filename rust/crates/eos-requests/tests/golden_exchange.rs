//! Replays `requests/client/exchange_responses`, `exchange_encodings`,
//! `exchange_redirects` and `exchange_failures` of `parity/targets/requestsclient.py`: a call of
//! `requests.request` against the scripted server, here run in the process of the test
//! (`common::server`), with what the server read and everything the caller reads.

mod common;

use common::server::{self, Seen, Server, Stuck};
use eos_parity::{Call, Error, Value as Golden};
use eos_requests::{Network, Response};

/// The normalization of the recorder (`_Normalize`): ports and object addresses.
struct Normalize {
    pairs: Vec<(String, &'static str)>,
    address: regex::Regex,
}

impl Normalize {
    fn new(port: u16, closed: u16, stuck: Option<u16>) -> Self {
        let mut pairs = vec![(port.to_string(), "PORT"), (closed.to_string(), "CLOSED")];
        if let Some(stuck) = stuck {
            pairs.push((stuck.to_string(), "STUCK"));
        }
        Normalize {
            pairs,
            address: regex::Regex::new(" at 0x[0-9a-f]+").expect("a valid pattern"),
        }
    }

    fn text(&self, value: &str) -> String {
        let mut value = value.to_owned();
        for (number, name) in &self.pairs {
            for host in ["127.0.0.1", "localhost"] {
                value = value.replace(&format!("{host}:{number}"), &format!("{host}:{name}"));
            }
            value = value.replace(&format!("port={number}"), &format!("port={name}"));
        }
        self.address.replace_all(&value, " at 0xADDR").into_owned()
    }

    fn data(&self, value: &[u8]) -> Vec<u8> {
        let mut value = value.to_vec();
        for (number, name) in &self.pairs {
            for host in ["127.0.0.1", "localhost"] {
                value = server::replace(
                    &value,
                    format!("{host}:{number}").as_bytes(),
                    format!("{host}:{name}").as_bytes(),
                );
            }
        }
        value
    }
}

fn headers(items: &[(String, String)], norm: &Normalize) -> Golden {
    Golden::list(items.iter().map(|(name, value)| {
        Golden::list([Golden::from(name.as_str()), Golden::from(norm.text(value))])
    }))
}

/// `_response(response, norm)` of the recorder.
fn response(response: &Response, norm: &Normalize) -> common::Answer {
    let n = |text: &str| norm.text(text);
    let request = &response.request;
    Ok(Golden::map([
        ("status_code", Golden::Int(i64::from(response.status_code))),
        ("reason", Golden::from(response.reason.as_str())),
        ("ok", Golden::Bool(response.ok())),
        ("url", Golden::from(norm.text(&response.url))),
        ("headers", headers(response.headers.items(), norm)),
        (
            "headers_repr",
            Golden::from(norm.text(&response.headers.repr())),
        ),
        (
            "encoding",
            response
                .encoding
                .as_deref()
                .map_or(Golden::Null, Golden::from),
        ),
        ("content", Golden::Bytes(response.content.clone())),
        (
            "text",
            common::attempt(response.text().map(Golden::from), &n)?,
        ),
        (
            "json",
            common::attempt(response.json().map(|v| common::from_py(&v)), &n)?,
        ),
        (
            "raise_for_status",
            common::attempt(response.raise_for_status().map(|()| Golden::Null), &n)?,
        ),
        ("repr", Golden::from(response.repr())),
        (
            "history",
            Golden::list(response.history.iter().map(|item| {
                Golden::list([
                    Golden::Int(i64::from(item.status_code)),
                    Golden::from(norm.text(&item.url)),
                ])
            })),
        ),
        (
            "request",
            Golden::map([
                ("method", Golden::from(request.method.as_str())),
                ("url", Golden::from(norm.text(&request.url))),
                ("headers", headers(request.headers.items(), norm)),
                (
                    "headers_repr",
                    Golden::from(norm.text(&request.headers.repr())),
                ),
                ("body", common::optional_bytes(request.body.as_deref())),
            ]),
        ),
    ]))
}

fn seen(items: &[Seen], norm: &Normalize) -> Golden {
    Golden::list(items.iter().map(|item| {
        Golden::map([
            ("connection", Golden::Int(item.connection)),
            (
                "head",
                Golden::list(item.head.iter().map(|line| Golden::Bytes(norm.data(line)))),
            ),
            ("body", Golden::Bytes(item.body.clone())),
        ])
    }))
}

/// `exchange(answers, method, url, options)` of the recorder, as entries.
fn exchange(call: &Call) -> Result<Vec<(&'static str, common::Answer)>, Error> {
    let closed = server::closed_port();
    let mut server = Server::bind();
    let port = server.port;
    server.start(server::answers(call.arg("answers")?, port, closed)?);
    let template = call.arg("url")?.as_str()?;
    let stuck = if template.contains("{stuck}") {
        Some(Stuck::bind().ok_or_else(|| Error::Value("no stuck port".to_owned()))?)
    } else {
        None
    };
    let stuck_port = stuck.as_ref().map(|s| s.port);
    let norm = Normalize::new(port, closed, stuck_port);
    let url = template
        .replace("{port}", &port.to_string())
        .replace("{closed}", &closed.to_string())
        .replace("{stuck}", &stuck_port.unwrap_or(0).to_string());
    let arguments = common::arguments(call.arg("options")?)?;
    let outcome = eos_requests::request(
        &Network::new(),
        call.arg("method")?.as_str()?,
        &url,
        &arguments,
    );
    let outcome = match outcome {
        Ok(answer) => response(&answer, &norm).map(|r| Golden::map([("response", r)])),
        Err(error) if error.class() == eos_requests::Class::Unported => {
            Err(error.message().to_owned())
        }
        Err(error) => Ok(Golden::map([(
            "raised",
            common::exception(&error, &|text| norm.text(text)),
        )])),
    };
    drop(stuck);
    let seen = seen(&server.finish(), &norm);
    // What the server read after a refusal is not what the reference sent.
    let seen = match &outcome {
        Ok(_) => Ok(seen),
        Err(reason) => Err(reason.clone()),
    };
    Ok(vec![("seen", seen), ("outcome", outcome)])
}

#[test]
fn responses_as_requests_hands_them_over() -> Result<(), Error> {
    common::replay_entries("requests/client/exchange_responses", &[], exchange)
}

#[test]
fn content_encodings_as_urllib3_decodes_them() -> Result<(), Error> {
    common::replay_entries("requests/client/exchange_encodings", &[], exchange)
}

/// A cookie of a response sent along a redirect needs the cookie jar of the session.
const REDIRECTS_REFUSED: [&str; 2] = [
    "redirect with cookie: seen",
    "redirect with cookie: outcome",
];

#[test]
fn redirects_as_requests_follows_them() -> Result<(), Error> {
    common::replay_entries(
        "requests/client/exchange_redirects",
        &REDIRECTS_REFUSED,
        exchange,
    )
}

#[test]
fn failures_as_requests_raises_them() -> Result<(), Error> {
    common::replay_entries("requests/client/exchange_failures", &[], exchange)
}
