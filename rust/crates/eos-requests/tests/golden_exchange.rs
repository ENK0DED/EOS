//! Replays `requests/client/exchange_responses`, `exchange_encodings`,
//! `exchange_redirects` and `exchange_failures` of `parity/targets/requestsclient.py`: a call of
//! `requests.request` against the scripted server, here run in the process of the test
//! (`common::server`), with what the server read and everything the caller reads.

mod common;

use common::server::{self, Seen, Server, Stuck};
use eos_parity::{Call, Error, Value as Golden};
use eos_requests::Network;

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
        Ok(answer) => common::response(&answer, &|text| norm.text(text))
            .map(|r| Golden::map([("response", r)])),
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
