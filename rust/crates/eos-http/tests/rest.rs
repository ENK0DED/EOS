//! The REST case `a/docs` against the parity application in process: every request
//! that the framework answers alone matches the recorded answer (status, the headers
//! except the transport headers, the body). The requests that need a handler of EOS
//! answer the 500 of their stub and are listed in `NEEDS_HANDLER`.

mod common;

use std::io::{Read, Write};
use std::net::TcpStream;
use std::time::Duration;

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

#[test]
fn a_docs_matches_without_the_handlers() {
    let case = common::json(&common::parity_rest().join("golden/a/docs.json"));
    let server = common::Server::start(false);
    let mut differing = Vec::new();
    for exchange in case["exchanges"]
        .as_array()
        .unwrap_or_else(|| panic!("exchanges"))
    {
        let label = exchange["label"].as_str().unwrap_or_default().to_owned();
        let request = &exchange["request"];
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
        wanted.sort();
        answered.sort();
        let body = if method == "HEAD" {
            Vec::new()
        } else {
            common::case_body(&recorded["body"])
        };
        let same = recorded["status"].as_u64() == Some(u64::from(answer.status))
            && wanted == answered
            && body == answer.body;
        if !same {
            differing.push(label);
        }
    }
    assert_eq!(
        differing, NEEDS_HANDLER,
        "the requests of a/docs that differ"
    );
}
