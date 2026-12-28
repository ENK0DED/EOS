//! REST cases against the parity application on a port: every request of `a/docs`
//! that the framework answers alone matches the recorded answer (status, the headers
//! except the transport headers, the body); the requests that need a handler of EOS
//! answer the 500 of their stub and are listed in `NEEDS_HANDLER`. The control requests
//! of `e/sequence` and `c/first_step` match as well.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::sync::Arc;
use std::time::Duration;

use eos_http::log::{LogSink, MemoryLog};
use eos_http::parity::Pins;
use eos_http::retention::{JobFn, PyNum, RetentionManager};
use eos_pydantic::value::Value;

/// The requests of `a/docs` that need the handler of an operation.
const NEEDS_HANDLER: &[&str] = &["unknown algorithm", "unknown algorithm in capitals"];

/// `format.TRANSPORT_HEADERS`.
const TRANSPORT_HEADERS: &[&str] = &[
    "date",
    "server",
    "connection",
    "keep-alive",
    "transfer-encoding",
];

struct Answer {
    status: u16,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

fn find(data: &[u8], needle: &[u8]) -> Option<usize> {
    data.windows(needle.len())
        .position(|window| window == needle)
}

/// Send one request and read one answer, framed by `content-length`.
fn send(addr: std::net::SocketAddr, raw: &[u8], head_request: bool) -> Answer {
    let mut stream = TcpStream::connect(addr).unwrap_or_else(|e| panic!("{e}"));
    stream
        .set_read_timeout(Some(Duration::from_secs(10)))
        .unwrap_or_else(|e| panic!("{e}"));
    stream.write_all(raw).unwrap_or_else(|e| panic!("{e}"));
    let mut data = Vec::new();
    let mut chunk = vec![0u8; 65_536];
    let head_end = loop {
        if let Some(end) = find(&data, b"\r\n\r\n") {
            break end;
        }
        let count = stream.read(&mut chunk).unwrap_or_else(|e| panic!("{e}"));
        assert!(count > 0, "closed before the head: {data:?}");
        data.extend_from_slice(&chunk[..count]);
    };
    let head = String::from_utf8_lossy(&data[..head_end]).into_owned();
    let mut lines = head.split("\r\n");
    let status_line = lines.next().unwrap_or_default();
    let status: u16 = status_line
        .split(' ')
        .nth(1)
        .and_then(|code| code.parse().ok())
        .unwrap_or_else(|| panic!("status line {status_line:?}"));
    let headers: Vec<(String, String)> = lines
        .filter_map(|line| line.split_once(": "))
        .map(|(name, value)| (name.to_ascii_lowercase(), value.to_owned()))
        .collect();
    let length: usize = headers
        .iter()
        .find(|(name, _)| name == "content-length")
        .and_then(|(_, value)| value.parse().ok())
        .unwrap_or(0);
    let length = if head_request { 0 } else { length };
    let mut body = data[head_end + 4..].to_vec();
    while body.len() < length {
        let count = stream.read(&mut chunk).unwrap_or_else(|e| panic!("{e}"));
        assert!(count > 0, "closed in the body");
        body.extend_from_slice(&chunk[..count]);
    }
    body.truncate(length);
    Answer {
        status,
        headers,
        body,
    }
}

/// Replays the exchanges of the REST case `name` that `only` selects on `server`: the
/// labels of those sent and of those that differ.
fn replay(
    name: &str,
    server: &common::Server,
    only: impl Fn(&serde_json::Value) -> bool,
) -> (Vec<String>, Vec<String>) {
    let case = common::json(&common::parity_rest().join(format!("golden/{name}.json")));
    let mut sent = Vec::new();
    let mut differing = Vec::new();
    for exchange in case["exchanges"]
        .as_array()
        .unwrap_or_else(|| panic!("exchanges"))
    {
        let request = &exchange["request"];
        if !only(request) {
            continue;
        }
        let label = exchange["label"].as_str().unwrap_or_default().to_owned();
        let method = request["method"].as_str().unwrap_or_default();
        let mut raw = format!(
            "{method} {} HTTP/1.1\r\n",
            request["target"].as_str().unwrap_or_default()
        )
        .into_bytes();
        for pair in request["headers"]
            .as_array()
            .unwrap_or_else(|| panic!("headers"))
        {
            raw.extend_from_slice(
                format!(
                    "{}: {}\r\n",
                    pair[0].as_str().unwrap_or_default(),
                    pair[1].as_str().unwrap_or_default()
                )
                .as_bytes(),
            );
        }
        raw.extend_from_slice(b"\r\n");
        raw.extend_from_slice(&common::case_body(&request["body"]));
        let answer = send(server.addr, &raw, method == "HEAD");
        let recorded = &exchange["response"];
        let mut wanted: Vec<(String, String)> = recorded["headers"]
            .as_array()
            .unwrap_or_else(|| panic!("headers"))
            .iter()
            .map(|pair| {
                (
                    pair[0].as_str().unwrap_or_default().to_ascii_lowercase(),
                    pair[1].as_str().unwrap_or_default().to_owned(),
                )
            })
            .collect();
        let mut answered: Vec<(String, String)> = answer
            .headers
            .iter()
            .filter(|(name, _)| !TRANSPORT_HEADERS.contains(&name.as_str()))
            .cloned()
            .collect();
        // The native API extends the reference. Check its actual bytes and
        // length for both GET and HEAD while preserving all recorded headers.
        let native_schema = request["target"] == "/openapi.json";
        if native_schema {
            for (name, value) in &mut wanted {
                if name == "content-length" {
                    *value = eos_http::docs::OPENAPI_JSON.len().to_string();
                }
            }
        }
        wanted.sort();
        answered.sort();
        let body = if method == "HEAD" {
            Vec::new()
        } else if native_schema {
            eos_http::docs::OPENAPI_JSON.to_vec()
        } else {
            common::case_body(&recorded["body"])
        };
        let same = recorded["status"].as_u64() == Some(u64::from(answer.status))
            && wanted == answered
            && body == answer.body;
        if !same {
            differing.push(label.clone());
        }
        sent.push(label);
    }
    (sent, differing)
}

fn is_control(request: &serde_json::Value, route: &str) -> bool {
    request["target"].as_str() == Some(&format!("/__parity/{route}"))
}

#[test]
fn a_docs_matches_without_the_handlers() {
    let server = common::Server::start(false);
    let (_, differing) = replay("a/docs", &server, |_| true);
    assert_eq!(
        differing, NEEDS_HANDLER,
        "the requests of a/docs that differ"
    );
}

/// The clock requests of `e/sequence` move the clock and answer as recorded; the
/// others need the handlers of EOS.
#[test]
fn e_sequence_clock_requests_match() {
    let pins = Pins::new(0);
    let server = common::Server::start_with(Some(pins.clone()));
    let (sent, differing) = replay("e/sequence", &server, |request| {
        is_control(request, "clock")
    });
    assert_eq!(
        sent,
        ["one hour later", "two hours later", "three hours later"]
    );
    assert!(differing.is_empty(), "differing: {differing:?}");
    // 2026-09-16T11:20:30.500000+00:00
    assert_eq!(pins.now_us(), 1_789_557_630_500_000);
}

/// The step requests of `c/first_step` answer as recorded with stand-ins of the jobs the
/// lifespan of EOS registers (`server/eos.py`), all enabled as in the case's
/// configuration. The jobs themselves need EOS.
#[test]
fn c_first_step_step_requests_match_with_stand_in_jobs() {
    let pins = Pins::new(0);
    let log: Arc<dyn LogSink> = Arc::new(MemoryLog::default());
    let getter = Arc::new(|_key: &str| Ok(Value::Float(60.0)));
    let manager = RetentionManager::new(getter, PyNum::Int(10), Arc::new(|| 0.0), log);
    for name in [
        "supervise_eosdash",
        "autosave_config",
        "cache_clear",
        "save_measurements",
        "save_predictions",
        "compact_eos_database",
        "manage_energy",
    ] {
        manager
            .register(
                name,
                JobFn::Sync(Arc::new(|| Ok(()))),
                name,
                PyNum::Float(300.0),
                None,
                None,
            )
            .unwrap_or_else(|error| panic!("{}", error.error.str()));
    }
    pins.set_retention_manager(manager);
    let server = common::Server::start_with(Some(pins));
    let (sent, differing) = replay("c/first_step", &server, |request| {
        is_control(request, "step")
    });
    assert_eq!(sent, ["first step", "second step"]);
    assert!(differing.is_empty(), "differing: {differing:?}");
}
